//! Session recovery after a load or run is withdrawn.

use super::*;

#[test]
fn a_load_whose_module_faults_is_withdrawn_and_asks_again() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load m\n");
    let id = file_request(&outs, "m.fipe");
    let text = written(
        test_file(&mut repl, &id, "m.fipe", Some("pub a = (1.0 / 0.0)\n"))
            .unwrap(),
    );
    assert!(text.contains("the result is not finite"), "{text}");
    let text = written(test_feed(&mut repl, b"m.a\n\n"));
    assert!(
        text.starts_with(
            "1:1: error[RES003] resolve.unknown-name: unknown name"
        ),
        "{text}"
    );
    let outs = test_feed(&mut repl, b":load m\n");
    let id = file_request(&outs, "m.fipe");
    assert_eq!(
        written(
            test_file(&mut repl, &id, "m.fipe", Some("pub a = 2.5\n")).unwrap()
        ),
        "fipe> "
    );
    assert_eq!(written(test_feed(&mut repl, b"m.a\n\n")), "2.5\nfipe> ");
}

#[test]
fn a_withdrawn_load_leaves_its_path_free() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load a/m\n");
    let id = file_request(&outs, "a/m.fipe");
    let text = written(
        test_file(&mut repl, &id, "a/m.fipe", Some("pub a = (1.0 / 0.0)\n"))
            .unwrap(),
    );
    assert!(text.contains("the result is not finite"), "{text}");
    let outs = test_feed(&mut repl, b":load b/m\n");
    let id = file_request(&outs, "b/m.fipe");
    let text = written(
        test_file(&mut repl, &id, "b/m.fipe", Some("pub a = 2.5\n")).unwrap(),
    );
    assert_eq!(text, "fipe> ");
    assert_eq!(written(test_feed(&mut repl, b"m.a\n\n")), "2.5\nfipe> ");
}

#[test]
fn a_line_whose_run_faults_is_withdrawn() {
    let mut repl = Repl::new();
    let text = written(test_feed(
        &mut repl,
        b"stop = n => fault \"stop\"\n\nx: Integer = stop 1\n\n",
    ));
    assert!(text.contains("error[RUN009] run.message: stop"), "{text}");
    assert_eq!(
        written(test_feed(&mut repl, b"x + 1\n\n")),
        "1:1: error[RES003] resolve.unknown-name: unknown name: the line that bound `x` was withdrawn; give it again\nx + 1\n^\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"x = 1\n\nx + 1\n\n")),
        "2\nfipe> "
    );
    // `:t` reads the last line that stood.
    let text = written(test_feed(&mut repl, b"y = (1.0 / 0.0)\n\n:t\n\n"));
    assert!(text.contains("x + 1: Integer\n"), "{text}");
}

#[test]
fn a_name_of_a_withdrawn_line_says_why_it_is_unknown() {
    let mut repl = Repl::new();
    let text = written(test_feed(&mut repl, b"x = 1.0 / 0.0\n\n"));
    assert!(text.contains("the result is not finite"), "{text}");
    let text = written(test_feed(&mut repl, b"x + 1.0\n\n"));
    assert!(
        text.starts_with(
            "1:1: error[RES003] resolve.unknown-name: unknown name: the line that bound `x` was withdrawn; give it again\n"
        ),
        "{text}"
    );
    let text = written(test_feed(&mut repl, b"y + 1.0\n\n"));
    assert!(
        text.starts_with(
            "1:1: error[RES003] resolve.unknown-name: unknown name\n"
        ),
        "{text}"
    );
}

#[test]
fn a_use_after_a_withdrawn_load_says_how_to_load_it_again() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load a/m\n");
    let id = file_request(&outs, "a/m.fipe");
    let text = written(
        test_file(&mut repl, &id, "a/m.fipe", Some("pub a = (1.0 / 0.0)\n"))
            .unwrap(),
    );
    assert!(text.contains("the result is not finite"), "{text}");
    let outs = test_feed(&mut repl, b"use m\n\n");
    let id = file_request(&outs, "m.fipe");
    let text = written(test_file(&mut repl, &id, "m.fipe", None).unwrap());
    assert_eq!(
        text,
        "`m`: error[REP013] repl.withdrawn-load: the earlier load of a/m.fipe was withdrawn. \
         Check the file, then repeat your original line or `:load` command with its original path.\n\
         1:5: error[RES012] resolve.unknown-module: unknown module\nuse m\n    ^\nfipe> "
    );
}

#[test]
fn a_withdrawn_load_keeps_a_tab_distinct_from_backslash_t() {
    const TAB: &str = "café\tone/m.fipe";
    const LETTERS: &str = "café\\tone/m.fipe";
    for (path, other, number) in [(TAB, LETTERS, 42), (LETTERS, TAB, 17)] {
        let mut repl = Repl::new();
        let line = format!(":load {path}\n");
        let first = file_request(&test_feed(&mut repl, line.as_bytes()), path);
        let fault =
            test_file(&mut repl, &first, path, Some("pub n = 1.0 / 0.0\n"))
                .unwrap();
        assert!(written(fault).contains("error[RUN003]"));

        let id = file_request(&test_feed(&mut repl, b"use m\n\n"), "m.fipe");
        let missing = test_file(&mut repl, &id, "m.fipe", None).unwrap();
        assert_eq!(
            written(missing),
            "`m`: error[REP013] repl.withdrawn-load: the earlier load of café\\tone/m.fipe was withdrawn. \
             Check the file, then repeat your original line or `:load` command with its original path.\n\
             1:5: error[RES012] resolve.unknown-module: unknown module\nuse m\n    ^\nfipe> "
        );

        let id = file_request(&test_feed(&mut repl, line.as_bytes()), path);
        assert_ne!(id, first);
        assert_eq!(repl.file(&id, other, None), Err(DriveError::WrongRequest));
        let file = format!("pub n = {number}\n");
        let loaded = test_file(&mut repl, &id, path, Some(&file)).unwrap();
        assert_eq!(written(loaded), "fipe> ");
        assert_eq!(
            written(test_feed(&mut repl, b"m.n\n\n")),
            format!("{number}\nfipe> ")
        );
    }
}

#[test]
fn a_withdrawn_child_is_requested_again_through_its_parent() {
    const PATH: &str = "book/fs.fipe";
    let mut repl = Repl::new();
    let request_child = |repl: &mut Repl| {
        let book = file_request(&test_feed(repl, b"use book\n\n"), "book.fipe");
        let source = "pub use self.fs as item\n";
        let outs = test_file(repl, &book, "book.fipe", Some(source)).unwrap();
        file_request(&outs, PATH)
    };
    let id = request_child(&mut repl);
    let fault =
        test_file(&mut repl, &id, PATH, Some("pub n = 1.0 / 0.0\n")).unwrap();
    assert!(written(fault).contains("error[RUN003]"));
    let id = request_child(&mut repl);
    let missing = test_file(&mut repl, &id, PATH, None).unwrap();
    assert_eq!(
        written(missing),
        "`book.fs`: error[REP013] repl.withdrawn-load: the earlier load of book/fs.fipe was withdrawn. \
         Check the file, then repeat your original line or `:load` command with its original path.\n\
         book.fipe:1:9: error[RES012] resolve.unknown-module: unknown module\n\
         pub use self.fs as item\n        ^^^^^^^\nfipe> "
    );
    let id = request_child(&mut repl);
    let loaded = test_file(&mut repl, &id, PATH, Some("pub n = 42\n")).unwrap();
    assert_eq!(written(loaded), "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"book.item.n\n\n")),
        "42\nfipe> "
    );
}

/// A line withdrawn after its run Faulted, and one withdrawn after its
/// run was abandoned at a call, leave the machine and session at the
/// line before: its value stays, and the name can be bound again.
#[test]
fn withdrawal_after_a_fault_and_after_an_abandon_keeps_the_prefix() {
    let mut repl = hosted_ping();
    written(test_feed(&mut repl, b"a = 5\n\n"));
    let call = call_request(&test_feed(&mut repl, b"b = ping a\n\n"));
    let text = written(
        test_answer(&mut repl, &call, |_| Reply::Value(Err("no".into())))
            .unwrap(),
    );
    assert!(text.contains("error[RUN008] run.host: host: no"), "{text}");
    let call = call_request(&test_feed(&mut repl, b"b = ping a\n\n"));
    let outs = repl.interrupt();
    written(drain(&mut repl, outs));
    assert_eq!(
        answer(&mut repl, &call, |_| panic!("late")),
        Err(DriveError::WrongRequest)
    );
    assert!(written(test_feed(&mut repl, b"b\n\n")).contains("withdrawn"));
    let call = call_request(&test_feed(&mut repl, b"b = ping a\n\n"));
    written(
        test_answer(&mut repl, &call, |_| Reply::Value(Ok(Value::Int(6))))
            .unwrap(),
    );
    assert_eq!(
        written(test_feed(&mut repl, b"(a, b)\n\n")),
        "(5, 6)\nfipe> "
    );
}

/// The machine forgets a withdrawn line as the session does: a module the
/// line initialised before its run Faulted, or was abandoned at a call,
/// is asked for and initialised again by the line given next, so the
/// call sees the new file's value and not the one the withdrawn run made.
#[test]
fn a_withdrawn_run_s_module_is_initialised_again() {
    const LINE: &[u8] = b"use m\nx = ping m.a\n\n";
    let mut repl = hosted_ping();
    let load = |repl: &mut Hosted, text: &str| {
        let file = file_request(&test_feed(repl, LINE), "m.fipe");
        call_request(&test_file(repl, &file, "m.fipe", Some(text)).unwrap())
    };
    let call = load(&mut repl, "pub a = 1\n");
    let text = written(
        test_answer(&mut repl, &call, |call| {
            assert_eq!(call.arguments(), &[Value::Int(1)]);
            Reply::Value(Err("no".into()))
        })
        .unwrap(),
    );
    assert!(text.contains("error[RUN008] run.host: host: no"), "{text}");
    let call = load(&mut repl, "pub a = 2\n");
    let outs = repl.interrupt();
    written(drain(&mut repl, outs));
    assert_eq!(repl.answer(&call), Err(DriveError::WrongRequest));
    let call = load(&mut repl, "pub a = 3\n");
    let text = written(
        test_answer(&mut repl, &call, |call| {
            assert_eq!(call.arguments(), &[Value::Int(3)]);
            Reply::Value(Ok(Value::Int(30)))
        })
        .unwrap(),
    );
    assert_eq!(text, "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b"(m.a, x)\n\n")),
        "(3, 30)\nfipe> "
    );
}
