//! Host sources, reloads, file and call requests and stale answers.

use super::*;

#[test]
#[should_panic(
    expected = "cannot create the REPL: the host's offers were refused: \
         error[ADM022] admission.invalid-call: the machine cannot accept \
         this operation in its current state"
)]
fn a_constructor_profile_error_names_the_host_profile() {
    let _ = Repl::with_host((), |_| Err(RunError::InvalidCall));
}

#[test]
fn host_loads_the_fixtures_and_keeps_accepted_lines() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"x = 1\n:host\n");
    assert_eq!(host(&mut repl, outs), "host: tests/fixtures/host\nfipe> ");
    let text = written(test_feed(&mut repl, b"ls -l /etc\n:r ls\n:r x\n"));
    assert!(text.contains("ls: value commands.ls"), "{text}");
    assert!(text.contains("x: binding at line 1"), "{text}");
}

#[test]
fn host_replays_whole_entries() {
    let mut repl = Repl::new();
    let outs =
        test_feed(&mut repl, b"x = 'a\n\nb'\n\n## Doc.\n\nv = 7\n:host\n");
    let text = host(&mut repl, outs);
    assert!(!text.contains("quote") && !text.contains("owner"), "{text}");
    let text = written(test_feed(&mut repl, b":t x\n:t v\n"));
    assert!(
        text.contains("x: String") && text.contains("Doc.\nv: Integer"),
        "{text}"
    );
}

#[test]
fn host_directory_is_a_path_not_repl_input() {
    let mut repl = Repl::new();
    let outs = repl.host_directory("dir\n:q").unwrap();
    let file = file_request(&outs, "dir\n:q/commands.fipe");
    let reply = repl.file(&file, "dir\n:q/commands.fipe", None).unwrap();
    assert_eq!(written(reply),
        "dir\\n:q/commands.fipe: error[REP015] repl.host-file: host file not found or unreadable\nfipe> ");
    assert_eq!(written(repl.host_directory("dir\0suffix").unwrap()),
        "error[REP014] repl.host-nul: host path contains a NUL character in `dir\\u{0}suffix`\n");
}

#[test]
fn a_hosted_session_hands_each_call_to_the_driver_and_goes_on() {
    let mut repl = hosted();
    let outs = test_feed(&mut repl, b":host\n");
    host(&mut repl, outs);
    assert_eq!(written(test_feed(&mut repl, b"use text\n\n")), "fipe> ");
    let outs = test_feed(&mut repl, b"x = text.trim \"  a  \"\n\n");
    let id = call_request(&outs);
    let outs = test_answer(&mut repl, &id, |call| {
        let tables = call.tables();
        assert_eq!(tables.declarations[call.declaration()].label, "trim");
        assert_eq!(call.arguments(), &[Value::text("  a  ")]);
        Reply::Value(Ok(Value::text("a")))
    })
    .unwrap();
    assert_eq!(written(outs), "fipe> ");
    assert_eq!(written(test_feed(&mut repl, b"x\n\n")), "\"a\"\nfipe> ");
    // A failed answer Faults the line, which is withdrawn.
    let outs = test_feed(&mut repl, b"y = text.trim \"b\"\n\n");
    let id = call_request(&outs);
    let text = written(
        test_answer(&mut repl, &id, |_| {
            Reply::Value(Err(String::from("refused")))
        })
        .unwrap(),
    );
    assert!(
        text.contains("error[RUN008] run.host: host: refused"),
        "{text}"
    );
    assert!(written(test_feed(&mut repl, b"y\n\n")).contains("unknown name"));
    // Nothing waits otherwise, and a file answer is not a call's.
    assert_eq!(
        test_answer(&mut repl, &id, |_| panic!("stale callback")),
        Err(DriveError::WrongRequest)
    );
    let outs = test_feed(&mut repl, b"text.trim \"c\"\n\n");
    let id = call_request(&outs);
    assert_eq!(
        test_file(&mut repl, &id, "x.fipe", None),
        Err(DriveError::WrongRequest)
    );
    let outs =
        test_answer(&mut repl, &id, |_| Reply::Value(Ok(Value::text("c"))))
            .unwrap();
    assert_eq!(written(outs), "\"c\"\nfipe> ");
}

#[test]
fn host_sources_load_declarations_without_file_requests() {
    let mut repl = Repl::new();
    let sources: Vec<(&str, &str)> = HOST
        .iter()
        .map(|(path, text)| {
            (
                path.rsplit('/').next().unwrap().trim_end_matches(".fipe"),
                *text,
            )
        })
        .collect();
    let text = written(
        test_host_sources(&mut repl, "tests/fixtures/host", &sources).unwrap(),
    );
    assert_eq!(text, "host: tests/fixtures/host\nfipe> ");
    let text = written(test_feed(&mut repl, b":r ls\n"));
    assert!(text.contains("ls: value commands.ls"), "{text}");
}

#[test]
fn supplied_nested_host_modules_keep_their_names_and_complete() {
    let mut repl = Repl::new();
    written(
        test_host_sources(
            &mut repl,
            "host",
            &[
                ("text.open", "## Open text.\npub new = 7"),
                ("client.open", "## Show a region.\npub new = 9"),
            ],
        )
        .unwrap(),
    );
    let result = written(test_feed(
        &mut repl,
        b"use text.open\nopen.new + client.open.new\n\n",
    ));
    assert!(result.contains("16"), "{result}");
    assert_eq!(repl.complete("text.").candidates, ["open"]);
    assert_eq!(repl.complete("text.open.").candidates, ["new"]);
    assert_eq!(repl.complete("open.").candidates, ["new"]);
}

#[test]
fn stale_call_ids_never_invoke_callbacks_or_answer_later_calls() {
    let mut repl = hosted();
    written(
        test_host_sources(
            &mut repl,
            "host",
            &[("commands", "pub ping: Integer -> Integer")],
        )
        .unwrap(),
    );
    let first = call_request(&test_feed(&mut repl, b"(ping 1, ping 2)\n\n"));
    let second = call_request(
        &test_answer(&mut repl, &first, |_| Reply::Value(Ok(Value::Int(1))))
            .unwrap(),
    );
    assert_ne!(first, second);
    assert_eq!(first, first.clone());
    assert_eq!(format!("{first:?}"), "RequestId(..)");
    let calls = repl.host_mut().calls;
    assert_eq!(
        test_answer(&mut repl, &first, |_| Reply::Value(Ok(Value::Int(99)))),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(repl.host_mut().calls, calls);
    let mut foreign = hosted();
    written(
        test_host_sources(
            &mut foreign,
            "host",
            &[("commands", "pub ping: Integer -> Integer")],
        )
        .unwrap(),
    );
    let other = call_request(&test_feed(&mut foreign, b"ping 9\n\n"));
    assert_eq!(
        test_answer(&mut repl, &other, |_| panic!("foreign callback")),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(
        test_host_sources(&mut repl, "replacement", &[]),
        Err(DriveError::Busy)
    );
    assert_eq!(repl.host_directory("replacement"), Err(DriveError::Busy));
    assert!(test_feed(&mut repl, b"buffered = 3\n\n").is_empty());
    assert_eq!(
        written(
            test_answer(&mut repl, &second, |_| Reply::Value(Ok(Value::Int(
                2
            ))))
            .unwrap()
        ),
        "(1, 2)\nfipe> "
    );
    assert_eq!(
        test_answer(&mut repl, &second, |_| panic!("duplicate callback")),
        Err(DriveError::WrongRequest)
    );
    assert!(written(test_feed(&mut repl, b":t buffered\n"))
        .contains("buffered: Integer"));
}

#[test]
fn file_ids_check_kind_path_and_host_replacement_before_mutation() {
    let mut repl = hosted();
    let id = file_request(
        &test_feed(&mut repl, b"use shape\nshape.answer\n\n"),
        "shape.fipe",
    );
    assert_eq!(
        test_answer(&mut repl, &id, |_| panic!("file is not a call")),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(
        test_file(&mut repl, &id, "other.fipe", Some("invalid source")),
        Err(DriveError::WrongRequest)
    );
    let mut other = Repl::new();
    let foreign =
        file_request(&test_feed(&mut other, b"use shape\n\n"), "shape.fipe");
    assert_eq!(
        test_file(&mut repl, &foreign, "shape.fipe", None),
        Err(DriveError::WrongRequest)
    );
    // A token of another kind is refused even when its supplied path is current.
    let mut caller = hosted();
    written(
        test_host_sources(
            &mut caller,
            "host",
            &[("commands", "pub ping: () -> ()")],
        )
        .unwrap(),
    );
    let call = call_request(&test_feed(&mut caller, b"ping ()\n\n"));
    assert_eq!(
        test_file(&mut repl, &call, "shape.fipe", None),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(
        test_file(&mut caller, &call, "shape.fipe", None),
        Err(DriveError::WrongRequest)
    );
    assert_eq!(
        test_host_sources(&mut repl, "replacement", &[]),
        Err(DriveError::Busy)
    );
    assert_eq!(repl.host_directory("replacement"), Err(DriveError::Busy));
    assert_eq!(
        written(
            test_file(&mut repl, &id, "shape.fipe", Some("pub answer = 7"))
                .unwrap()
        ),
        "7\nfipe> "
    );
    assert_eq!(
        test_file(&mut repl, &id, "shape.fipe", None),
        Err(DriveError::WrongRequest)
    );
    written(
        test_answer(&mut caller, &call, |_| {
            Reply::Value(Ok(value::Value::Unit))
        })
        .unwrap(),
    );
}

#[test]
fn repeated_host_file_paths_require_fresh_request_ids() {
    let mut repl = Repl::new();
    let outs = repl.host_directory("tests/fixtures/host").unwrap();
    let first = file_request(&outs, HOST[0].0);
    let next =
        test_file(&mut repl, &first, HOST[0].0, Some(HOST[0].1)).unwrap();
    let second = file_request(&next, HOST[1].0);
    assert_ne!(first, second);
    assert_eq!(
        test_file(&mut repl, &first, HOST[1].0, Some("invalid")),
        Err(DriveError::WrongRequest)
    );
    let mut outs = next;
    for (path, text) in &HOST[1..] {
        let id = file_request(&outs, path);
        outs = test_file(&mut repl, &id, path, Some(text)).unwrap();
    }
    written(outs);
    let outs = repl.host_directory("tests/fixtures/host").unwrap();
    let current = file_request(&outs, HOST[0].0);
    assert_ne!(first, current);
    assert_eq!(
        test_file(&mut repl, &first, HOST[0].0, Some("invalid")),
        Err(DriveError::WrongRequest)
    );
    host(&mut repl, outs);
}

std::thread_local! {
    static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// [`answers`] without `pong`, counting how often it is built.
fn without_pong(
    checked_declarations: CheckedDeclarations,
) -> Result<Offers<'static, Answers, Reply>, RunError> {
    BUILT.set(BUILT.get() + 1);
    let offer_rows = (0..checked_declarations.members().len())
        .filter(|selector| {
            checked_declarations.members()[*selector].member.name != "pong"
        })
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|member| {
            Offer::new(member, Transport::Value, |host: &mut Answers, call| {
                host.calls += 1;
                (host.next.take().expect("an answer is set"))(&call)
            })
        })
        .collect();
    Offers::new(checked_declarations, offer_rows, OfferLimits::default())
}

/// Reloading builds a new session, machine and offers for the new
/// declarations. Replay runs without the host. A call to a newly
/// declared member then reaches the host.
#[test]
fn a_host_reload_builds_a_new_session_machine_and_profile() {
    use fipe_repl_core::ResetReason;
    let before = BUILT.get();
    let mut repl = Repl::with_host(Answers::default(), without_pong);
    let ping = [("commands", "pub ping: Integer -> Integer")];
    written(test_host_sources(&mut repl, "old", &ping).unwrap());
    assert_eq!(written(test_feed(&mut repl, b"x = 4\n\n")), "fipe> ");
    let reset = reset_gate(
        &repl
            .host_sources(
                "new",
                &[("commands", "pub twice: Integer -> Integer")],
            )
            .unwrap(),
        ResetReason::HostReplacement,
    );
    let outs = repl.resume(&reset).unwrap();
    let text = written(drain(&mut repl, outs));
    assert_eq!(text, "host: new\nfipe> ");
    // Built for the prelude, then once per declaration set.
    assert_eq!(BUILT.get() - before, 3);
    assert!(written(test_feed(&mut repl, b"ping x\n\n")).contains("unknown"));
    let call = call_request(&test_feed(&mut repl, b"twice x\n\n"));
    let text = written(
        test_answer(&mut repl, &call, |call| {
            assert_eq!(call.arguments(), &[Value::Int(4)]);
            Reply::Value(Ok(Value::Int(8)))
        })
        .unwrap(),
    );
    assert_eq!(text, "8\nfipe> ");
    assert_eq!(repl.host_mut().calls, 1);
}

/// A run that reaches a member the host does not offer is refused
/// before it starts. The line is withdrawn without a boundary or call.
#[test]
fn a_run_the_profile_cannot_serve_is_refused_before_any_effect() {
    let mut repl = Repl::with_host(Answers::default(), without_pong);
    let sources = [(
        "commands",
        "pub ping: Integer -> Integer\npub pong: Integer -> Integer",
    )];
    written(test_host_sources(&mut repl, "host", &sources).unwrap());
    let outs = repl.feed(b"y = pong 1\n\n");
    let text = written(outs);
    assert!(
        text.starts_with(
            "not run: error[ADM014] admission.missing-member: the host does not implement \
             required member 122"
        ),
        "{text}"
    );
    assert_eq!(repl.host_mut().calls, 0);
    assert!(written(test_feed(&mut repl, b"y\n\n")).contains("withdrawn"));
}

#[test]
fn a_host_declaration_index_follows_the_file_requests() {
    let mut repl = Repl::new();
    let mut outs = test_feed(&mut repl, b":host modules\n");
    for name in ["commands", "fs", "sys", "cli", "text", "config"] {
        let path = format!("modules/{name}.fipe");
        let id = file_request(&outs, &path);
        let source = if name == "fs" {
            "pub foo: Absent\n"
        } else {
            ""
        };
        outs = test_file(&mut repl, &id, &path, Some(source)).unwrap();
    }
    assert_eq!(written(outs),
        "modules: the declarations are refused: error[ADM028] admission.invalid-declaration: \
         invalid declaration contract reported at module index 1, bytes 9..15\nfipe> ");
}

#[test]
fn a_host_module_named_main_is_refused_before_replacement() {
    let mut repl = Repl::new();
    let old = [("helper", "pub n = 7")];
    written(test_host_sources(&mut repl, "old", &old).unwrap());
    let replies = repl.host_sources("new", &[("main", "pub n = 8")]).unwrap();
    assert_eq!(
        written(replies),
        "new: error[HST004] host.main: host file main.fipe conflicts with the program entry\nfipe> "
    );
    let result = written(test_feed(&mut repl, b"use helper\nhelper.n\n\n"));
    assert!(result.ends_with("7\nfipe> "), "{result}");
}
