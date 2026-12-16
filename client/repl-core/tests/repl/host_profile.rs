//! Host selection, environment grants and replacement by the host command.

use super::*;
use fipe_host::{EnvGrants, Environment, Host, Policy, SourceProfile};

/// A Standard REPL whose `env.args` answers `args`, or `Unavailable`
/// when `None`, as `--no-args` grants it.
fn standard(args: Option<Vec<String>>) -> Repl<Host> {
    let mut environment = args.map_or_else(Environment::new, |args| {
        Environment::new().with_args(args).unwrap()
    });
    environment.grants = EnvGrants {
        args: true,
        ..EnvGrants::default()
    };
    Repl::with_prepared_host(
        Host::new(Policy::none()).with_environment(environment),
        Host::offers,
        SourceProfile::Standard.declarations(),
        SourceProfile::Standard.prepared().unwrap(),
    )
}

/// Feed `bytes`, answering each host call with the host.
fn run(repl: &mut Repl<Host>, bytes: &[u8]) -> String {
    let mut outs = test_feed(repl, bytes);
    let mut text = String::new();
    while let Some(Out::Call { id }) =
        outs.pop_if(|out| matches!(out, Out::Call { .. }))
    {
        text += &written(outs);
        let next = repl.answer(&id).unwrap();
        outs = drain(repl, next);
    }
    text + &written(outs)
}

#[test]
fn standard_args_are_known_empty() {
    let mut repl = standard(Some(Vec::new()));
    assert_eq!(written(test_feed(&mut repl, b"")), "fipe> ");
    assert_eq!(run(&mut repl, b"use std.env\n\n"), "fipe> ");
    assert_eq!(run(&mut repl, b"env.args ()\n\n"), "Ok []\nfipe> ");
}

#[test]
fn no_args_leaves_args_unavailable() {
    let mut repl = standard(None);
    assert_eq!(
        run(&mut repl, b"use std.env\n\nenv.args ()\n\n"),
        "Err Unavailable\nfipe> "
    );
}

#[test]
fn std_path_runs_from_the_library() {
    const P: &[u8] = b"use std.path\n\npath.parse \"a/b\" | \
        { Ok p => path.components p, Err _ => [] }\n\n";
    let mut repl = standard(Some(Vec::new()));
    assert_eq!(run(&mut repl, P), "[\"a\", \"b\"]\nfipe> ");
    let mut repl = Repl::with_prepared_host(
        Host::new(Policy::none()),
        Host::offers,
        SourceProfile::None.declarations(),
        SourceProfile::None.prepared().unwrap(),
    );
    assert_eq!(run(&mut repl, P), "[\"a\", \"b\"]\nfipe> ");
}

#[test]
fn completion_lists_the_library_module_members() {
    let mut repl = standard(Some(Vec::new()));
    run(&mut repl, b"use std.env\n\n");
    let completion = repl.complete("env.");
    for member in ["args", "cwd", "get", "vars"] {
        assert!(
            completion.candidates.iter().any(|c| c == member),
            "{member}: {:?}",
            completion.candidates
        );
    }
    assert!(repl.complete("st").candidates.contains(&"std".into()));
}

#[test]
fn a_withdrawn_line_keeps_the_library() {
    let mut repl = standard(Some(Vec::new()));
    // The Fault withdraws the entry, its `use` lines with it.
    let text = run(
        &mut repl,
        b"use std.path\nuse std.env\n\
          env.args () | { Ok xs => 1 / (len xs), Err _ => 0 }\n\n",
    );
    assert!(
        text.contains("fault at 3:30: error[RUN005] run.refuted: division by zero: divisor is 0"),
        "{text}"
    );
    let text = run(&mut repl, b"path.parse \"a\"\n\n");
    assert!(text.contains("unknown name"), "{text}");
    let text = run(&mut repl, b"use std.env\n\nenv.args ()\n\n");
    assert_eq!(text, "Ok []\nfipe> ");
    let text = run(&mut repl, b":ir\n");
    assert!(!text.contains("no checked unit"), "{text}");
}

#[test]
fn host_replaces_the_library() {
    let mut repl = standard(Some(Vec::new()));
    run(&mut repl, b"use std.env\n\n");
    assert!(repl.complete("st").candidates.contains(&"std".into()));
    let outs = test_feed(&mut repl, b":host\n");
    let text = host(&mut repl, outs);
    assert!(
        text.ends_with("host: tests/fixtures/host\nfipe> "),
        "{text}"
    );
    // Completion no longer offers the retired library.
    let candidates = repl.complete("st").candidates;
    assert!(!candidates.contains(&"std".into()), "{candidates:?}");
    let outs = test_feed(&mut repl, b"use std.env\n\n");
    let id = file_request(&outs, "std.fipe");
    let text = written(test_file(&mut repl, &id, "std.fipe", None).unwrap());
    assert!(text.contains("unknown module"), "{text}");
}
