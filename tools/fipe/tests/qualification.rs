//! Std qualification: each program, built by `fipe build` with the x86-64
//! backend and with `--llvm`, prints what `fipe run` prints under the same
//! profile, exits as it exits and needs the same budget.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

/// (stdout, stderr, exit code).
type Shown = (String, String, i32);

/// A fresh directory `name` under the tests' target directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `libfipe_native_rt.a`, built once per test binary in its own target
/// directory, in the test's own profile.
fn runtime() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("runtime");
        let release = !cfg!(debug_assertions);
        let status = Command::new(env!("CARGO"))
            .args(["build", "--locked", "--offline", "--manifest-path"])
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../native/runtime/Cargo.toml"),
            )
            .arg("--target-dir")
            .arg(&target)
            .args(release.then_some("--release"))
            .status()
            .unwrap();
        assert!(status.success(), "the runtime does not build");
        let profile = if release { "release" } else { "debug" };
        target.join(profile).join("libfipe_native_rt.a")
    })
}

/// `exe ARGS...` in `dir` with `input` on stdin and `FIPE_BUDGET` set to
/// `budget`, or unset.
fn run_exe(
    dir: &Path,
    exe: &Path,
    args: &[&str],
    input: &[u8],
    budget: Option<u64>,
) -> Shown {
    let mut command = Command::new(exe);
    command
        .args(args)
        .current_dir(dir)
        .env_remove("FIPE_BUDGET")
        // No compilation cache: a Legacy run checks cold and writes none.
        .env("FIPE_CACHE_DIR", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(budget) = budget {
        command.env("FIPE_BUDGET", budget.to_string());
    }
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap(),
    )
}

/// `fipe ARGS...` in `dir`, with `input` on stdin.
fn fipe(dir: &Path, args: &[&str], input: &[u8]) -> Shown {
    run_exe(
        dir,
        Path::new(env!("CARGO_BIN_EXE_fipe")),
        args,
        input,
        None,
    )
}

/// `fipe run` of `file` under `profile`, within `budget` when given.
fn run(dir: &Path, profile: &str, file: &str, budget: Option<u64>) -> Shown {
    let budget = budget.map(|budget| budget.to_string());
    let mut args = vec!["run", "--host-profile", profile, file];
    if let Some(budget) = &budget {
        args.extend(["--budget", budget]);
    }
    fipe(dir, &args, b"")
}

/// What `fipe build` of `file` under `profile` gives, with `more`
/// options, and the executable it wrote.
fn build(
    dir: &Path,
    file: &str,
    profile: &str,
    more: &[&str],
) -> (Shown, PathBuf) {
    let exe = dir.join(format!("{file}{}.exe", more.concat()));
    let runtime = runtime().to_str().unwrap();
    let mut args = vec!["build", "--host-profile", profile, file];
    args.extend(["-o", exe.to_str().unwrap(), "--runtime", runtime]);
    args.extend(more);
    (fipe(dir, &args, b""), exe)
}

/// The smallest budget for which `ok` holds, which holds for every
/// larger one: doubled up to it, then halved down.
fn least(ok: impl Fn(u64) -> bool) -> u64 {
    let mut high = 1;
    while !ok(high) {
        high *= 2;
        assert!(high < 1 << 40, "no budget suffices");
    }
    let mut low = high / 2;
    // `ok(low)` fails (or `low` is 0), `ok(high)` holds.
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if ok(mid) {
            high = mid;
        } else {
            low = mid;
        }
    }
    high
}

/// Qualifies `text` under `profile`: `fipe run` gives an output `ok`
/// accepts, as each native executable does unbounded; the native price
/// (the least budget the x86-64 executable passes `ok` at) is where
/// `fipe run --budget` and the LLVM executable start to pass too. A
/// deterministic program's `ok` names its one output. Returns the price
/// and the two executables.
fn qualify(
    name: &str,
    profile: &str,
    text: &str,
    ok: impl Fn(&Shown) -> bool,
) -> (u64, [PathBuf; 2]) {
    let dir = scratch(&format!("qualification-{name}"));
    let file = format!("{name}.fipe");
    fs::write(dir.join(&file), text).unwrap();
    let ran = run(&dir, profile, &file, None);
    assert!(ok(&ran), "{name}: run {ran:?}");
    let exes = [&[][..], &["--llvm"]].map(|more| {
        let (built, exe) = build(&dir, &file, profile, more);
        assert_eq!(built, (String::new(), String::new(), 0), "{name}");
        exe
    });
    for exe in &exes {
        let native = run_exe(&dir, exe, &[], b"", None);
        assert!(ok(&native), "{name} {}: {native:?}", exe.display());
    }
    let price =
        least(|budget| ok(&run_exe(&dir, &exes[0], &[], b"", Some(budget))));
    let run_at = |budget| ok(&run(&dir, profile, &file, Some(budget)));
    assert!(run_at(price), "{name}: run at the native price {price}");
    assert!(
        !run_at(price - 1),
        "{name}: run below the native price {price}"
    );
    let llvm_at = |budget| ok(&run_exe(&dir, &exes[1], &[], b"", Some(budget)));
    assert!(llvm_at(price), "{name}: LLVM at the price {price}");
    assert!(!llvm_at(price - 1), "{name}: LLVM below the price {price}");
    eprintln!("{name}: price {price}");
    (price, exes)
}

/// Exit 0, no error output, and stdout one integer that `ok` accepts.
fn integer(ok: impl Fn(i128) -> bool) -> impl Fn(&Shown) -> bool {
    move |(stdout, stderr, code)| {
        *code == 0
            && stderr.is_empty()
            && stdout.trim_end().parse().is_ok_and(&ok)
    }
}

const HELLO: &str = "[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)\n";

/// Legacy hello and the same text under Standard, whose header carries
/// time and no resource use: `fipe run`'s output at one ordinary price.
#[test]
fn hello_runs_at_the_ordinary_price_under_both_profiles() {
    let printed = |out: &Shown| out == &("12\n".into(), String::new(), 0);
    let (legacy, _) = qualify("hello-legacy", "legacy", HELLO, printed);
    let (standard, _) = qualify("hello-standard", "standard", HELLO, printed);
    assert_eq!(legacy, standard);
}

/// A Standard program that uses `std.time` arithmetic only.
#[test]
fn standard_time_arithmetic_runs_as_it_runs() {
    let text = "use std.time\ntime.duration 3 | { Ok d => time.add d d, \
        Err e => Err e } | { Ok d => time.nanoseconds d, Err _ => 0 }\n";
    qualify("pure", "standard", text, |out| {
        out == &("6\n".into(), String::new(), 0)
    });
}

/// Two monotonic readings: an `Ok` duration, at the VM's price.
#[test]
fn monotonic_elapsed_runs_as_it_runs() {
    let text = "use std.time\ntime.monotonic_now () | { Ok a => \
        time.monotonic_now () | { Ok b => time.elapsed a b, Err e => Err e \
        }, Err e => Err e }\n";
    qualify("elapsed", "standard", text, integer(|n| n >= 0));
}

/// A wall reading: a positive timestamp, as `fipe run` prints one.
#[test]
fn wall_time_has_the_shape_run_prints() {
    let text = "use std.time\ntime.wall_now ()\n";
    qualify("wall", "standard", text, integer(|n| n > 0));
}

/// A 5 ms sleep between two readings: the native clocks show at least
/// 5 ms elapsed, so the executable did not finish before the due time.
#[test]
fn sleep_waits_natively_for_its_due_time() {
    const DUE: i128 = 5_000_000;
    let text = "use std.time\ntime.monotonic_now () | { Ok a => \
        time.sleep (time.Duration 5000000) | { Ok _ => \
        time.monotonic_now () | { Ok b => time.elapsed a b, Err e => Err e \
        }, Err e => Err e }, Err e => Err e }\n";
    let (_, exes) = qualify("sleep", "standard", text, integer(|n| n >= DUE));
    // The process itself outlives the due time.
    for exe in exes {
        let start = Instant::now();
        let out = run_exe(exe.parent().unwrap(), &exe, &[], b"", None);
        assert!(
            start.elapsed() >= Duration::from_millis(5),
            "{}",
            exe.display()
        );
        assert!(integer(|n| n >= DUE)(&out), "{}: {out:?}", exe.display());
    }
}

/// `--host-profile none` has no `std.time`: `fipe build` refuses the
/// script as `fipe run` does, before reading its input.
#[test]
fn the_none_profile_refuses_std_time_before_input() {
    let dir = scratch("qualification-none");
    fs::write(dir.join("t.fipe"), "use std.time\ns => len s\n").unwrap();
    let ran = fipe(&dir, &["run", "--host-profile", "none", "t.fipe"], b"in");
    let (stdout, stderr, code) = &ran;
    assert_eq!((stdout.as_str(), *code), ("", 2), "{stderr}");
    assert!(
        stderr.starts_with("t.fipe:1:5: the module exports no such name\n"),
        "{stderr}"
    );
    for more in [&[][..], &["--llvm"]] {
        let (built, exe) = build(&dir, "t.fipe", "none", more);
        assert_eq!(built, ran, "{more:?}");
        assert!(!exe.exists(), "{more:?}");
    }
}

/// An `Instant` held in a tuple: the VM's output and price.
#[test]
fn an_instant_in_a_tuple_runs_as_it_runs() {
    let text = "use std.time\npair = time.monotonic_now () | { Ok i => \
        Ok (i, 1), Err e => Err e }\npair | { Ok (i, n) => time.elapsed i \
        i, Err e => Err e }\n";
    qualify("tuple", "standard", text, |out| {
        out == &("0\n".into(), String::new(), 0)
    });
}

/// An `Instant` held in a Vec: the VM's output and price.
#[test]
fn an_instant_in_a_vec_runs_as_it_runs() {
    let text = "use std.time\nv = time.monotonic_now () | { Ok i => Ok [i], \
        Err e => Err e }\nv | { Ok [i] => time.elapsed i i, Ok _ => Err \
        time.Range, Err e => Err e }\n";
    qualify("vec", "standard", text, |out| {
        out == &("0\n".into(), String::new(), 0)
    });
}

/// An `Instant` packed at `Instant | Integer` and unpacked by its tag:
/// the VM's output and price.
#[test]
fn a_packed_instant_runs_as_it_runs() {
    let text = "use std.time\nuse std.time.[Instant]\n\
        d: Instant | Integer -> Integer = { Instant i => time.elapsed i i \
        | { Ok _ => 0, Err _ => 2 }, Integer n => n }\n\
        time.monotonic_now () | { Ok i => d i, Err _ => 3 }\n";
    qualify("pack", "standard", text, |out| {
        out == &("0\n".into(), String::new(), 0)
    });
}
