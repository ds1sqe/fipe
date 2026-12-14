extern crate std;

use super::*;
use alloc::string::ToString;
use std::collections::VecDeque;

fn drain(repl: &mut Repl, outs: Vec<Out>) -> Vec<Out> {
    let mut pending = VecDeque::from(outs);
    let mut result = Vec::new();
    while let Some(out) = pending.pop_front() {
        match out {
            Out::Start { resume, .. }
            | Out::End { resume, .. }
            | Out::Reset { resume, .. } => {
                pending.extend(repl.resume(&resume).unwrap());
            }
            other => result.push(other),
        }
    }
    result
}

fn request(outs: &[Out], expected: &str) -> RequestId {
    outs.iter()
        .find_map(|out| match out {
            Out::File { id, path } if path == expected => Some(id.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected {expected}: {outs:?}"))
}

#[test]
fn repeated_queries_leave_files_paths_and_completion_unchanged() {
    let mut repl = Repl::new();
    let outs = repl.feed(b"use kept\n\n");
    let id = request(&outs, "kept.fipe");
    let outs = repl.file(&id, "kept.fipe", Some("pub n = 7")).unwrap();
    drain(&mut repl, outs);
    let source = repl.session.source().to_string();
    let files = repl.files.clone();
    let paths = repl.paths.clone();
    let completion = repl.complete("pha").candidates;
    // A query must not erase the explanation of an earlier withdrawn load.
    repl.withdrawn_loads
        .push(("phantom".into(), "old/phantom.fipe".into()));
    let withdrawn = repl.withdrawn_loads.clone();

    for command in [":t", ":r", ":ir", ":mir"] {
        for _ in 0..10 {
            let outs = repl.feed(format!("{command} use phantom\n").as_bytes());
            let id = request(&outs, "phantom.fipe");
            let outs =
                repl.file(&id, "phantom.fipe", Some("pub a = 1")).unwrap();
            assert!(!outs.is_empty());
            drain(&mut repl, outs);
            // Help accepts a name, so it must see no query-only module.
            let outs = repl.feed(b":help phantom\n");
            assert!(outs.iter().any(|out| matches!(out, Out::Write(bytes) if bytes.starts_with(b"no name `phantom` in scope\n"))));
            assert_eq!(repl.session.source(), source);
            assert_eq!(repl.files, files);
            assert_eq!(repl.paths, paths);
            assert_eq!(repl.withdrawn_loads, withdrawn);
            assert_eq!(repl.complete("pha").candidates, completion);
            assert!(repl.query_files.is_empty());
        }
    }

    let mut fresh = Repl::new();
    for session in [&mut repl, &mut fresh] {
        let outs = session.feed(b":load elsewhere/phantom.fipe\n");
        let id = request(&outs, "elsewhere/phantom.fipe");
        let outs = session
            .file(&id, "elsewhere/phantom.fipe", Some("pub a = 2"))
            .unwrap();
        drain(session, outs);
        assert_eq!(session.cached("phantom"), Some("pub a = 2"));
        assert_eq!(session.complete("pha").candidates, ["phantom"]);
        assert_eq!(session.path("phantom"), "elsewhere/phantom.fipe");
        let outs = session.feed(b"phantom.a\n\n");
        let outs = drain(session, outs);
        assert!(outs.iter().any(
            |out| matches!(out, Out::Write(bytes) if bytes.starts_with(b"2\n"))
        ));
    }
}

#[test]
fn interrupted_queries_drop_partial_file_replies() {
    let mut repl = Repl::new();
    let outs = repl.feed(b":t use phantom\n");
    let id = request(&outs, "phantom.fipe");
    let outs = repl
        .file(&id, "phantom.fipe", Some("pub use self.child"))
        .unwrap();
    request(&outs, "phantom/child.fipe");
    assert_eq!(repl.query_files.len(), 1);
    assert!(repl.files.is_empty());
    assert!(repl.paths.is_empty());
    assert!(repl.complete("pha").candidates.is_empty());
    repl.interrupt();
    assert!(repl.query_files.is_empty());
}

#[test]
fn query_diagnostics_keep_the_file_text_until_rendered() {
    let mut repl = Repl::new();
    let outs = repl.feed(b":t use phantom\n");
    let id = request(&outs, "phantom.fipe");
    let outs = repl
        .file(&id, "phantom.fipe", Some("pub a = missing"))
        .unwrap();
    let text: String = outs
        .iter()
        .filter_map(|out| match out {
            Out::Write(bytes) => Some(String::from_utf8_lossy(bytes)),
            _ => None,
        })
        .collect();
    assert!(text.contains("phantom.fipe:1:"), "{text}");
    assert!(text.contains("pub a = missing"), "{text}");
    assert!(repl.query_files.is_empty());
    assert!(repl.files.is_empty());
    assert!(repl.paths.is_empty());
}
