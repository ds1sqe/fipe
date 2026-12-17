//! Real scripts run by the std host in fresh temporary directories:
//! the listing, reading and writing it performs, the write roots it
//! keeps, its input and its exit codes.
mod common;
#[path = "run/imports.rs"]
mod imports;

use common::{Shared, Temp};
use fipe_host::{Host, Policy};
use fipe_host_runner::{load, Graph, HostRun, LoadError};
use fipe_lex::lex;
use fipe_parse::parse;
use fipe_value::value;
use fipe_vm::vm;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

impl Temp {
    /// A fresh directory under the system's temporary directory, removed
    /// when dropped.
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "fipe-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }

    fn file(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

/// What a run wrote and how it exited.
struct Ran {
    success: String,
    error: String,
    exit: u8,
}

/// Run `script` written to `cwd/script.fipe`, `cwd` the working
/// directory, with further write roots, arguments and input.
fn run_with(
    cwd: &Path,
    script: &str,
    allow: &[PathBuf],
    args: &[&str],
    input: &[u8],
) -> Ran {
    let path = cwd.join("script.fipe");
    fs::write(&path, script).unwrap();
    let script = load(&path).unwrap_or_else(|error| panic!("{error}"));
    let policy = Policy::new(cwd, allow).unwrap();
    let mut host = Host::new(policy)
        .with_args(args.iter().map(|arg| String::from(*arg)).collect());
    let (observation, exit) = host.run_trusted(&script, &mut &input[..], None);
    Ran {
        success: String::from_utf8(observation.success).unwrap(),
        error: String::from_utf8(observation.error).unwrap(),
        exit,
    }
}

fn run(cwd: &Path, script: &str) -> Ran {
    run_with(cwd, script, &[], &[], b"")
}

#[test]
fn a_listing_filtered_and_counted_over_a_temp_tree() {
    let temp = Temp::new();
    temp.file("tree/big.txt", &"x".repeat(100));
    temp.file("tree/small.txt", "x");
    temp.file("tree/huge.log", &"x".repeat(300));
    temp.file("tree/sub/deep.txt", &"x".repeat(500));
    let ran = run(
        &temp.0,
        "ls ./tree | filter (e => e.size > 50) | len\n\
         ls -r -depth 2 ./tree -name \"*.txt\" | map .path\n",
    );
    assert_eq!(ran.error, "");
    assert_eq!(ran.exit, 0);
    // The directory `sub` is an entry too, sized by the file system, so
    // the count is of files over 50 bytes, plus `sub` when it is.
    let sub = fs::metadata(temp.path("tree/sub")).unwrap().len();
    let expected = 2 + usize::from(sub > 50);
    assert_eq!(
        ran.success,
        format!(
            "{expected}\n[\"./tree/big.txt\", \"./tree/small.txt\", \
             \"./tree/sub/deep.txt\"]\n"
        )
    );
}

#[test]
fn a_file_is_found_read_and_grepped() {
    let temp = Temp::new();
    temp.file("notes.md", "buy milk\ncall home\nbuy bread\n");
    let ran = run(
        &temp.0,
        "cat ./notes.md | lines | len\n\
         cat ./notes.md | grep \"buy\"\n\
         find ./absent |: (e => e.name) || \"none\"\n\
         [:e] = find ./notes.md\n\
         e.name\n",
    );
    assert_eq!(ran.error, "");
    assert_eq!(ran.success, "3\nbuy milk\nbuy bread\n\nnone\nnotes.md\n");
    let ran = run(&temp.0, "cat ./absent");
    assert_eq!(ran.exit, 1);
    assert_eq!(ran.error, "fault in main at 1:5: error[RUN008] run.host: host: no entry ./absent\n");
}

#[test]
fn removing_a_parent_entry_is_refused_and_it_survives() {
    let temp = Temp::new();
    let x = temp.file("x", "keep");
    fs::create_dir(temp.path("work")).unwrap();
    let ran = run(&temp.path("work"), "rm ../x");
    assert_eq!(ran.exit, 1, "{}", ran.error);
    assert_eq!(ran.error, "../x is outside the write roots\n");
    assert_eq!(fs::read_to_string(x).unwrap(), "keep");
}

#[test]
fn a_link_leaving_the_write_roots_is_refused() {
    let temp = Temp::new();
    let outside = temp.file("outside/target", "keep");
    fs::create_dir(temp.path("work")).unwrap();
    std::os::unix::fs::symlink(temp.path("outside"), temp.path("work/dir"))
        .unwrap();
    std::os::unix::fs::symlink(&outside, temp.path("work/file")).unwrap();
    let work = temp.path("work");
    // Through a linked directory: rm is an `Err`, put a Fault.
    let ran = run(&work, "rm ./dir/target");
    assert_eq!(ran.exit, 1);
    assert!(
        ran.error.contains("outside the write roots"),
        "{}",
        ran.error
    );
    let ran = run(&work, "put ./dir/new \"x\"");
    assert_eq!(ran.exit, 1);
    assert!(
        ran.error
            .starts_with("fault in main at 1:1: error[RUN008] run.host: host:"),
        "{}",
        ran.error
    );
    assert!(!temp.path("outside/new").exists());
    // Through a linked file: the write would land outside.
    let ran = run(&work, "append ./file \"x\"");
    assert_eq!(ran.exit, 1);
    assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
    // Removing the link removes the link, never its target.
    let ran = run(&work, "rm ./file");
    assert_eq!(ran.exit, 0, "{}", ran.error);
    assert!(!temp.path("work/file").exists());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
}

#[test]
fn an_absolute_path_outside_is_refused() {
    let temp = Temp::new();
    let victim = temp.file("elsewhere/victim", "keep");
    fs::create_dir(temp.path("work")).unwrap();
    let work = temp.path("work");
    let ran = run(&work, &format!("rm {}", victim.display()));
    assert_eq!(ran.exit, 1);
    assert!(
        ran.error.contains("outside the write roots"),
        "{}",
        ran.error
    );
    let ran = run(&work, &format!("put {} \"x\"", victim.display()));
    assert_eq!(ran.exit, 1);
    assert!(
        ran.error.contains("outside the write roots"),
        "{}",
        ran.error
    );
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    // The working directory itself is never removed.
    let ran = run(&work, &format!("rm {}", work.display()));
    assert_eq!(ran.exit, 1);
    assert!(work.exists());
}

#[test]
fn put_and_append_write_inside_the_roots() {
    let temp = Temp::new();
    fs::create_dir(temp.path("work")).unwrap();
    fs::create_dir(temp.path("allowed")).unwrap();
    let allowed = temp.path("allowed/log");
    let ran = run_with(
        &temp.path("work"),
        &format!(
            "put ./out.txt \"ab\"\nappend ./out.txt \"cd\"\ncat ./out.txt\n\
             put {0} \"one\"\nappend {0} \"two\"\nput out \"done\\n\"\n\
             rm ./out.txt\n",
            allowed.display()
        ),
        &[temp.path("allowed")],
        &[],
        b"",
    );
    assert_eq!(ran.error, "");
    assert_eq!(ran.exit, 0);
    assert_eq!(ran.success, "abcd\ndone\n");
    assert!(!temp.path("work/out.txt").exists());
    assert_eq!(fs::read(&allowed).unwrap(), b"onetwo");
    // Without the allowance the same write is refused.
    let ran = run(
        &temp.path("work"),
        &format!("put {} \"x\"", allowed.display()),
    );
    assert_eq!(ran.exit, 1);
    assert_eq!(fs::read(&allowed).unwrap(), b"onetwo");
}

#[test]
fn a_with_cwd_moves_where_paths_resolve() {
    let temp = Temp::new();
    temp.file("sub/a", "hello");
    let ran = run(&temp.0, "with cwd ./sub { cat ./a }\nput ./sub/b \"x\"\n");
    assert_eq!(ran.error, "");
    assert_eq!(ran.success, "hello\n");
    assert!(temp.path("sub/b").exists());
}

#[test]
fn arguments_and_the_environment_are_the_processs() {
    let temp = Temp::new();
    let ran = run_with(
        &temp.0,
        "use cli\ncli.args\ncli.args | len\ncli.env \"FIPE_HOST_UNSET_VARIABLE\" || \"unset\"\n\
         cli.env \"PATH\" |: (p => (len p) > 0) || False\n",
        &[],
        &["a b", "c"],
        b"",
    );
    assert_eq!(ran.error, "");
    assert_eq!(ran.success, "[\"a b\", \"c\"]\n2\nunset\nTrue\n");
}

#[test]
fn resources_are_looked_up_and_listed() {
    let temp = Temp::new();
    temp.file("data/one", "1");
    temp.file("data/two", "22");
    let ran = run(
        &temp.0,
        &format!(
            "use fs\ndir = sys.lookup root {} | Rd<fs>\n\
             fs.list dir ./data | map .name\nfs.list dir ./data | map fs.size\n",
            temp.0.display()
        ),
    );
    assert_eq!(ran.error, "");
    assert_eq!(ran.success, "[\"one\", \"two\"]\n[1, 2]\n");
}

#[test]
fn text_is_wrapped_and_trimmed() {
    let temp = Temp::new();
    let ran = run(
        &temp.0,
        "use text\ntext.wrap -width 5 \"aa bb cc\"\ntext.trim \"  x  \"\n",
    );
    assert_eq!(ran.error, "");
    assert_eq!(ran.success, "aa bb\ncc\nx\n");
}

#[test]
fn standard_input_enters_a_string_or_bytes_spot() {
    let temp = Temp::new();
    let script =
        "count_lines: String -> Integer = s => s | lines | len\ncount_lines\n";
    let ran = run_with(&temp.0, script, &[], &[], b"a\nb\nc\n");
    assert_eq!((ran.success.as_str(), ran.exit), ("3\n", 0));
    let script = "size: Vec<U8> -> Integer = b => len b\nsize\n";
    let ran = run_with(&temp.0, script, &[], &[], b"\xff\x00");
    assert_eq!((ran.success.as_str(), ran.exit), ("2\n", 0));
    // Text that is not UTF-8, and a spot of another type, are refused
    // before any effect.
    let script = "put ./touched \"x\"\ncount_lines: String -> Integer = s => s | lines | len\ncount_lines\n";
    let ran = run_with(&temp.0, script, &[], &[], b"\xff");
    assert_eq!(ran.exit, 2);
    assert!(
        ran.error.contains(
            "error[HST008] host.input-utf8: host: the input is not UTF-8 text"
        ),
        "{}",
        ran.error
    );
    assert!(!temp.path("touched").exists());
    let script = "twice: Integer -> Integer = n => n * 2\ntwice\n";
    let ran = run_with(&temp.0, script, &[], &[], b"4");
    assert_eq!(ran.exit, 2);
    assert!(
        ran.error.contains("error[HST006] host.input-spot: host: host input enters only a String or Vec<U8> spot"),
        "{}",
        ran.error
    );
}

#[test]
fn the_exit_code_follows_the_runs_end() {
    let temp = Temp::new();
    let ran = run(&temp.0, "x: Result<Integer, String> = Ok 1\nx\n");
    assert_eq!((ran.success.as_str(), ran.exit), ("1\n", 0));
    let ran = run(&temp.0, "x: Result<Integer, String> = Err \"bad\"\nx\n");
    assert_eq!((ran.error.as_str(), ran.exit), ("bad\n", 1));
    let ran = run(&temp.0, "a = 1\nfault \"stop\"\n");
    assert_eq!(ran.exit, 1);
    assert_eq!(
        ran.error,
        "fault in main at 2:1: error[RUN009] run.message: stop\n"
    );
}

#[test]
fn a_script_loads_the_modules_it_uses_beside_it() {
    let temp = Temp::new();
    temp.file(
        "shapes.fipe",
        "##\n\n## Twice a number.\npub twice: Integer -> Integer = n => n * 2\n",
    );
    let ran = run(&temp.0, "use shapes.twice\ntwice 21\n");
    assert_eq!(ran.error, "");
    assert_eq!(ran.success, "42\n");
}

#[test]
fn a_script_that_does_not_check_is_located() {
    let temp = Temp::new();
    let path = temp.file("bad.fipe", "a = 1\nb = nope + 1\n");
    let Err(LoadError::Check(diagnostics)) = load(&path) else {
        panic!("the script checks")
    };
    assert_eq!(diagnostics[0].path, path);
    assert_eq!((diagnostics[0].line, diagnostics[0].column), (2, 5));
    let shown = diagnostics[0].to_string();
    assert!(
        shown.ends_with(
            "bad.fipe:2:5: error[RES003] resolve.unknown-name: unknown name"
        ),
        "{shown}"
    );
    assert!(matches!(
        load(&temp.path("absent.fipe")),
        Err(LoadError::Read { .. })
    ));
}

#[test]
fn a_failed_pattern_binding_writes_its_err_and_exits_1() {
    let temp = Temp::new();
    let ran = run(&temp.0, "[:n] = \"x\" | read<U64>\nn\n");
    assert_eq!(ran.exit, 1);
    assert_eq!(ran.success, "");
    assert_eq!(ran.error, "ParseError \"not an integer: \\\"x\\\"\"\n");
    // The same `Err` as the last line's value is written once.
    let ran = run(&temp.0, "\"x\" | read<U64>\n");
    assert_eq!(ran.exit, 1);
    assert_eq!(ran.error.matches("ParseError").count(), 1);
}

#[test]
fn a_streaming_host_writes_as_the_run_goes_and_keeps_nothing() {
    let temp = Temp::new();
    let path = temp.file(
        "script.fipe",
        "\"first\"\nput out \"second\\n\"\nErr \"third\"\n",
    );
    let script = load(&path).unwrap();
    let (out, err) = (Shared::default(), Shared::default());
    let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
        .streaming(out.clone(), err.clone());
    let (observation, exit) = host.run_trusted(&script, &mut &b""[..], None);
    assert_eq!(exit, 1);
    assert_eq!(observation.success, b"");
    assert_eq!(observation.error, b"");
    assert_eq!(out.0.borrow().as_slice(), b"first\nsecond\n");
    assert_eq!(err.0.borrow().as_slice(), b"third\n");
}

#[derive(Clone, Copy)]
enum OutputFailure {
    Write,
    Partial(usize),
    Flush,
}

#[derive(Default)]
struct OutputState {
    accepted: Vec<u8>,
    writes: usize,
    flushes: usize,
}

#[derive(Clone)]
struct FailingOutput {
    mode: OutputFailure,
    state: std::rc::Rc<std::cell::RefCell<OutputState>>,
}

impl FailingOutput {
    fn new(mode: OutputFailure) -> Self {
        Self {
            mode,
            state: std::rc::Rc::default(),
        }
    }

    fn snapshot(&self) -> (Vec<u8>, usize, usize) {
        let state = self.state.borrow();
        (state.accepted.clone(), state.writes, state.flushes)
    }
}

impl std::io::Write for FailingOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut state = self.state.borrow_mut();
        state.writes += 1;
        let count = match self.mode {
            OutputFailure::Write => 0,
            OutputFailure::Partial(limit) => {
                bytes.len().min(limit.saturating_sub(state.accepted.len()))
            }
            OutputFailure::Flush => bytes.len(),
        };
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "injected output write failure",
            ));
        }
        state.accepted.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.state.borrow_mut().flushes += 1;
        if matches!(self.mode, OutputFailure::Flush) {
            return Err(std::io::Error::other("injected output flush failure"));
        }
        Ok(())
    }
}

fn output_fault(result: &Result<value::Value, vm::Fault>) -> &str {
    match result {
        Err(vm::Fault {
            reason: value::Reason::Host(message),
            ..
        }) => message,
        other => panic!("expected Host output fault, got {other:?}"),
    }
}

#[test]
fn output_failure_consumes_tails_and_never_retries_either_writer() {
    let temp = Temp::new();
    for mode in [
        OutputFailure::Write,
        OutputFailure::Partial(2),
        OutputFailure::Flush,
    ] {
        let out = FailingOutput::new(mode);
        let err = Shared::default();
        let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
            .streaming(out.clone(), err.clone());
        host.sink.success.extend(b"abcdef");
        host.sink.error.extend(b"unattempted");
        let first = host.flush().unwrap_err();
        let before = out.snapshot();
        host.sink.success.extend(b"new discarded bytes");
        host.sink.error.extend(b"new error bytes");
        let next = host.flush().unwrap_err();
        assert_eq!(next.kind(), first.kind());
        assert_eq!(next.to_string(), first.to_string());
        assert_eq!(out.snapshot(), before);
        assert!(err.0.borrow().is_empty());
        assert!(host.sink.success.is_empty());
        assert!(host.sink.error.is_empty());
        let expected: &[u8] = match mode {
            OutputFailure::Write => b"",
            OutputFailure::Partial(_) => b"ab",
            OutputFailure::Flush => b"abcdef",
        };
        assert_eq!(before.0, expected);
    }
}

#[test]
fn output_pre_and_post_call_failures_preserve_earlier_effects_only() {
    for mode in [
        OutputFailure::Write,
        OutputFailure::Partial(2),
        OutputFailure::Flush,
    ] {
        for middle in ["\"payload\"", "put out \"payload\""] {
            let temp = Temp::new();
            let path = temp.file(
                "script.fipe",
                &format!(
                    "put ./before \"yes\"\n{middle}\nput ./after \"no\"\n"
                ),
            );
            let script = load(&path).unwrap();
            let out = FailingOutput::new(mode);
            let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
                .streaming(out.clone(), Shared::default());
            let (observation, code) =
                host.run_trusted(&script, &mut &b""[..], None);
            assert_eq!(code, 1);
            assert!(output_fault(&observation.result)
                .contains("cannot write output"));
            assert_eq!(fs::read(temp.path("before")).unwrap(), b"yes");
            assert!(!temp.path("after").exists());
            assert!(observation.success.is_empty());
            assert!(observation.error.is_empty());
            let before = out.snapshot();
            assert!(host.flush().is_err());
            assert_eq!(out.snapshot(), before);
            if matches!(mode, OutputFailure::Partial(_)) {
                assert_eq!(before.0, b"pa");
            }
        }
    }
}

#[test]
fn output_terminal_failure_changes_success_but_preserves_a_primary_fault() {
    let temp = Temp::new();
    let script = load(&temp.file("terminal.fipe", "42\n")).unwrap();
    for mode in [OutputFailure::Write, OutputFailure::Flush] {
        let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
            .streaming(FailingOutput::new(mode), Shared::default());
        let (observation, code) =
            host.run_trusted(&script, &mut &b""[..], None);
        assert_eq!(code, 1);
        assert!(
            output_fault(&observation.result).contains("cannot write output")
        );
    }
    let script = load(&temp.file("fault.fipe", "cat ./absent\n")).unwrap();
    let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
        .streaming(Shared::default(), FailingOutput::new(OutputFailure::Write));
    let (observation, code) = host.run_trusted(&script, &mut &b""[..], None);
    assert_eq!(code, 1);
    assert!(output_fault(&observation.result).contains("no entry ./absent"));
    assert!(host.flush().is_err());
}

#[test]
fn output_input_refusal_keeps_its_primary_fault_and_exit_two() {
    let temp = Temp::new();
    let path = temp.file(
        "input.fipe",
        "put ./after \"no\"\ncount: String -> Integer = s => len s\ncount\n",
    );
    let script = load(&path).unwrap();
    let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
        .streaming(Shared::default(), FailingOutput::new(OutputFailure::Flush));
    let (observation, code) =
        host.run_trusted(&script, &mut &b"\xff"[..], None);
    assert_eq!(code, 2);
    assert_eq!(
        output_fault(&observation.result),
        "the input is not UTF-8 text"
    );
    assert!(!temp.path("after").exists());
    assert!(observation.trace.is_empty());
    assert!(host.flush().is_err());
}

#[test]
fn output_poisoned_reuse_refuses_before_input_until_writers_are_replaced() {
    struct InputSpy(std::rc::Rc<std::cell::Cell<usize>>);
    impl std::io::Read for InputSpy {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            self.0.set(self.0.get() + 1);
            Ok(0)
        }
    }
    let temp = Temp::new();
    let script = load(&temp.file(
        "input.fipe",
        "put ./after \"no\"\ncount: String -> Integer = s => len s\ncount\n",
    ))
    .unwrap();
    let mut host = Host::new(Policy::new(&temp.0, &[]).unwrap())
        .streaming(FailingOutput::new(OutputFailure::Write), Shared::default());
    host.sink.success.extend(b"poison");
    assert!(host.flush().is_err());
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let (observation, code) =
        host.run_trusted(&script, &mut InputSpy(reads.clone()), None);
    assert_eq!(code, 2);
    assert_eq!(reads.get(), 0);
    assert!(!temp.path("after").exists());
    assert!(observation.trace.is_empty());
    assert!(output_fault(&observation.result).contains("cannot write output"));
    let out = Shared::default();
    let mut host = host.streaming(out.clone(), Shared::default());
    let (_, code) = host.run_trusted(&script, &mut &b"ok"[..], None);
    assert_eq!(code, 0);
    assert_eq!(fs::read(temp.path("after")).unwrap(), b"no");
    assert_eq!(out.0.borrow().as_slice(), b"2\n");
}

#[test]
fn aliased_module_paths_ignore_unrelated_alias_named_files() {
    let temp = Temp::new();
    temp.file("original.fipe", "pub n = 7");
    temp.file("alias.fipe", "this is invalid = = =");
    let ran = run(&temp.0, "use original as alias\nuse alias.n\nn");
    assert_eq!(ran.exit, 0);
    assert_eq!(ran.success, "7\n");
    assert_eq!(ran.error, "");
}

#[test]
fn explicit_children_repeat_recursively_and_share_root_modules() {
    let temp = Temp::new();
    temp.file("script/feature.fipe", "pub use self.helper\npub use shared\npub keep: helper.Point -> helper.Point = p => p");
    temp.file(
        "script/feature/helper.fipe",
        "pub use self.detail\npub type Point { pub x: Integer }",
    );
    temp.file("script/feature/helper/detail.fipe", "pub x = 7");
    temp.file("shared.fipe", "pub n = 1");
    temp.file("feature.fipe", "this is invalid = = =");
    temp.file("script/shared.fipe", "this is invalid = = =");
    let ran = run(&temp.0, "use self.feature\nuse shared\np: feature.helper.Point = feature.helper.Point { x: feature.helper.detail.x }\n(feature.keep p).x + feature.shared.n + shared.n");
    assert_eq!(ran.exit, 0);
    assert_eq!(ran.success, "9\n");
    assert_eq!(ran.error, "");
}

#[test]
fn an_explicit_unreadable_child_does_not_fall_back() {
    let temp = Temp::new();
    fs::create_dir_all(temp.path("script/shadow.fipe")).unwrap();
    temp.file("shadow.fipe", "pub x = 42");
    let program = temp.file("script.fipe", "use self.shadow\nshadow.x");
    let error = load(&program).unwrap_err();
    assert!(
        matches!(error, LoadError::Read { path, .. } if path == temp.path("script/shadow.fipe"))
    );
}

#[test]
fn companion_directories_do_not_create_modules_or_shadow_host_names() {
    let temp = Temp::new();
    temp.file("script/feature/helper.fipe", "pub x = 7");
    let program = temp.file("script.fipe", "use self.feature");
    assert!(matches!(load(&program), Err(LoadError::Check(_))));
    temp.file("script/cli.fipe", "this is invalid = = =");
    let ran = run(&temp.0, "use cli\ncli.args | len");
    assert_eq!(ran.exit, 0);
    assert_eq!(ran.success, "0\n");
}

#[test]
fn explicit_children_cannot_retarget_bare_imports_or_fall_back() {
    let temp = Temp::new();
    temp.file("helper.fipe", "pub n = 3");
    let code = "use helper\nhelper.n";
    assert_eq!(run(&temp.0, code).success, "3\n");
    temp.file("script/helper.fipe", "pub n = 7");
    assert_eq!(run(&temp.0, code).success, "3\n");
    assert_eq!(run(&temp.0, "use self.helper\nhelper.n").success, "7\n");
    temp.file("script/cli.fipe", "pub n = 9");
    assert_eq!(run(&temp.0, "use self.cli\ncli.n").success, "9\n");
    temp.file("absent.fipe", "pub n = 1");
    let program = temp.file("script.fipe", "use self.absent");
    assert!(matches!(load(&program), Err(LoadError::Check(_))));
}

#[test]
fn compile_fault_in_a_helper_reports_that_helpers_original_path_and_span() {
    let temp = Temp::new();
    let helper = "pub divide: Integer -> Integer = n => n / (n - n)\n";
    let helper_path = temp.file("helper.fipe", helper);
    let entry =
        temp.file("script.fipe", "use helper\nCompile (helper.divide 7)\n");
    let Err(LoadError::Check(errors)) = load(&entry) else {
        panic!("expected helper compile fault")
    };
    let [error] = errors.as_slice() else {
        panic!("{errors:?}")
    };
    assert_eq!(error.path, helper_path);
    let at = helper.find("(n - n)").unwrap();
    assert_eq!((error.line, error.column), (1, at + 1));
    assert!(error.message.contains("division by zero"), "{error:?}");
}

#[test]
fn file_prelude_is_neither_builtin_input_nor_builtin_fault_source() {
    let temp = Temp::new();
    temp.file(
        "prelude.fipe",
        "pub type String { Text }\npub crash = () => fault \"user source\"\n",
    );
    let ran = run_with(
        &temp.0,
        "use prelude as p\nf: p.String -> p.String = x => x\nf",
        &[],
        &[],
        b"input",
    );
    assert_eq!(ran.exit, 2);
    assert!(
        ran.error
            .contains("error[HST006] host.input-spot: host: host input enters only a String or Vec<U8> spot"),
        "{}",
        ran.error
    );
    let ran = run(&temp.0, "use prelude as p\np.crash ()");
    assert_eq!(ran.exit, 1);
    assert_eq!(
        ran.error,
        "fault in prelude at 2:19: error[RUN009] run.message: user source\n"
    );
}

#[test]
fn load_errors_distinguish_missing_owners_from_file_reads() {
    use fipe_base::error::{hst, Kind};
    let temp = Temp::new();
    let path = temp.path("script.fipe");
    let read = Graph::read(&path).unwrap_err();
    assert_eq!(read.entry(), Some(&hst::READ));
    assert_eq!(read.kind(), Some(Kind::Io));
    assert!(read.to_string().starts_with(&format!(
        "{}: error[HST001] host.read: cannot read: ",
        path.display()
    )));
    temp.file("script.fipe", "42\n");
    let graph = Graph::read(&path).unwrap();
    let missing = graph
        .with_imports(Some("book"), graph.entry().1)
        .unwrap_err();
    assert_eq!(missing.entry(), Some(&hst::MISSING_OWNER));
    assert_eq!(missing.kind(), Some(Kind::Name));
    assert!(
        matches!(&missing, LoadError::MissingOwner { path: entry, stem }
        if *entry == path && stem == "book")
    );
    assert_eq!(missing.to_string(), format!(
        "{}: error[HST002] host.missing-owner: missing original graph owner book", path.display()
    ));
}

#[test]
fn only_printed_host_paths_and_owner_names_escape_newlines() {
    let temp = Temp::new();
    let path = temp.path("one two\nthree.fipe");
    let error = Graph::read(&path).unwrap_err();
    assert!(
        matches!(&error, LoadError::Read { path: original, .. } if *original == path)
    );
    let message = error.to_string();
    assert!(message.contains("one two\\nthree.fipe: error[HST001] host.read: "));
    assert_eq!(message.lines().count(), 1);
    let existing = temp.file("one two.fipe", "42\n");
    let graph = Graph::read(&existing).unwrap();
    let owner = "a\nb";
    let error = graph
        .with_imports(Some(owner), graph.entry().1)
        .unwrap_err();
    assert!(
        matches!(&error, LoadError::MissingOwner { stem, .. } if stem == owner)
    );
    assert!(error.to_string().ends_with(
        "one two.fipe: error[HST002] host.missing-owner: missing original graph owner a\\nb"));
}

#[cfg(unix)]
#[test]
fn a_child_diagnostic_retains_its_original_parent_and_source() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let temp = Temp::new();
    let root = temp.0.join(OsStr::from_bytes(b"room\xfe"));
    let path = root.join(OsStr::from_bytes(b"book\xff\\n.fipe"));
    let read = Graph::read(&path).unwrap_err();
    assert!(
        matches!(&read, LoadError::Read { path: saved, .. } if *saved == path)
    );
    assert!(read
        .to_string()
        .contains(r"room\xfe/book\xff\\n.fipe: error[HST001]"));
    let child = path.with_extension("").join("child.fipe");
    fs::create_dir_all(child.parent().unwrap()).unwrap();
    fs::write(&path, "use self.child\nchild.n\n").unwrap();
    let source = "# café\npub n: Integer = True\n";
    fs::write(&child, source).unwrap();
    let graph = Graph::read(&path).unwrap();
    assert_eq!(graph.entry().0.path(), path);
    let (file, _) = graph.files().next().unwrap();
    assert_eq!(file.path(), child);
    assert_eq!(file.text(), source);
    let missing = graph
        .with_imports(Some("other"), graph.entry().1)
        .unwrap_err();
    assert!(missing
        .to_string()
        .contains(r"room\xfe/book\xff\\n.fipe: error[HST002]"));
    let error = load(&path).unwrap_err();
    let LoadError::Check(list) = &error else {
        panic!("expected a check error")
    };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].path, child);
    assert_eq!((list[0].line, list[0].column), (2, 18));
    assert!(error.to_string().ends_with(
        r"room\xfe/book\xff\\n/child.fipe:2:18: error[TYP004] type.mismatch: expected Integer, found Bool"
    ));
    assert_eq!(fs::read_to_string(&list[0].path).unwrap(), source);
}

#[test]
fn check_lists_keep_each_reason_and_prepare_keeps_its_own() {
    use fipe_admit::admit::PrepareError;
    use fipe_base::error::{adm, res, syn};
    let temp = Temp::new();
    let syntax = temp.file("syntax.fipe", "x = )\n");
    let names = temp.file("names.fipe", "absent\n");
    let Err(LoadError::Check(mut errors)) = load(&syntax) else {
        panic!("expected a syntax error");
    };
    let Err(LoadError::Check(second)) = load(&names) else {
        panic!("expected a name error");
    };
    errors.extend(second);
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0].entry, &syn::EXPECTED);
    assert_eq!(errors[1].entry, &res::UNKNOWN_NAME);
    let list = LoadError::Check(errors);
    assert_eq!(list.entry(), Some(&syn::EXPECTED));
    assert_eq!(list.kind(), Some(syn::EXPECTED.kind));
    assert_eq!(
        list.to_string(),
        format!(
            "{}:1:5: error[SYN002] syntax.expected: expected an expression\n\
         {}:1:1: error[RES003] resolve.unknown-name: unknown name",
            syntax.display(),
            names.display()
        )
    );
    let empty = LoadError::Check(Vec::new());
    assert_eq!((empty.entry(), empty.kind()), (None, None));
    assert!(empty.to_string().is_empty());
    let prepare = LoadError::Prepare(PrepareError::InvalidState);
    assert_eq!(prepare.entry(), Some(&adm::INVALID_STATE));
    assert_eq!(prepare.kind(), Some(adm::INVALID_STATE.kind));
    assert_eq!(
        prepare.to_string(),
        format!(
            "the script cannot be prepared: {}",
            PrepareError::InvalidState.diagnostic()
        )
    );
}

#[test]
fn retained_graph_keeps_paths_modules_and_case_overlays_coherent() {
    let temp = Temp::new();
    let path = temp.file("actual.fipe", "use self.owner\nTrue\n");
    temp.file("actual/owner.fipe", "use self.child as alias\n");
    temp.file("actual/owner/child.fipe", "pub n = 7\n");
    temp.file("extra.fipe", "pub n = 8\n");
    temp.file("alias.fipe", "broken syntax (\n");
    let graph = Graph::read(&path).unwrap();
    assert_eq!(graph.entry().0.path(), path);
    let owner = graph.file("actual.owner").unwrap();
    assert_eq!(owner.path(), temp.path("actual/owner.fipe"));
    assert_eq!(graph.files().count(), graph.modules().len());
    let fragment =
        parse::parse(lex::lex("use alias.n\nuse extra\nTrue")).unwrap();
    let overlay = graph.with_imports(Some("actual.owner"), &fragment).unwrap();
    assert_eq!(overlay.modules().len(), graph.modules().len() + 1);
    assert!(graph.file("extra").is_none());
    assert!(overlay.file("extra").is_some());
    assert_eq!(overlay.file("actual.owner").unwrap().text(), owner.text());
    for pattern in ["(alias)", "(alias, other)", "Box { alias }"] {
        let fragment = parse::parse(lex::lex(&format!(
            "{pattern} = value\nuse alias.n\nTrue"
        )))
        .unwrap();
        let overlay =
            graph.with_imports(Some("actual.owner"), &fragment).unwrap();
        assert_eq!(overlay.modules(), graph.modules(), "{pattern}");
    }
}

#[test]
fn grouped_tuple_and_record_shadows_never_read_decoy_files() {
    let temp = Temp::new();
    let path = temp.file("entry.fipe", "seed = 7\n");
    temp.file("shadow.fipe", "broken syntax (\n");
    let graph = Graph::read(&path).unwrap();
    for pattern in ["(shadow)", "(shadow, other)", "Box { shadow }"] {
        let fragment = parse::parse(lex::lex(&format!(
            "{pattern} = value\nuse shadow.n\nTrue"
        )))
        .unwrap();
        let overlay = graph.with_imports(None, &fragment).unwrap();
        assert!(overlay.modules().is_empty(), "{pattern}");
    }
}

#[test]
fn two_open_spots_name_the_input_count() {
    let temp = Temp::new();
    let script = load(&temp.file("script.fipe", "a b => a\n")).unwrap();
    let (ran, exit) = common::host(&temp.0, &[]).run_trusted(
        &script,
        &mut std::io::empty(),
        None,
    );
    assert_eq!(exit, 2);
    let detail = "host input enters a last line that is a function of one \
                  open spot; this one has 2";
    assert_eq!(
        ran.result.unwrap_err().reason,
        value::Reason::Host(detail.into())
    );
    assert_eq!(
        String::from_utf8(ran.error).unwrap(),
        format!(
            "fault in main at 1:1: error[RUN010] run.input-arity: {detail}\n"
        )
    );
}
