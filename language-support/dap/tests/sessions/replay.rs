//! Example and scripted session replay against trace fixtures.

use super::*;

/// A session's outputs against its example's trace fixture.
fn assert_observes(sent: &[Value], example: &str) {
    let expected = expected(example);
    assert_eq!(outputs(sent, "console"), expected.console, "{example}");
    assert_eq!(
        outputs(sent, "stdout").concat(),
        expected.success,
        "{example}"
    );
    assert_eq!(
        outputs(sent, "stderr").concat(),
        expected.error,
        "{example}"
    );
}

#[test]
fn an_example_under_its_trace_runs_to_terminated_with_its_calls() {
    let script = script("02-outcomes");
    let sent = drive(script["requests"].as_array().unwrap());
    for message in sent.iter().filter(|m| m["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    let events = events(&sent);
    let names: Vec<&str> = events
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(names.first(), Some(&"initialized"));
    assert_eq!(names[names.len() - 2..], ["exited", "terminated"]);
    assert_observes(&sent, "02-outcomes");
    let threads = sent
        .iter()
        .find(|m| m["command"] == "threads")
        .expect("a threads response");
    assert_eq!(threads["body"]["threads"][0]["id"], 1);
}

#[test]
fn every_example_with_a_trace_replays_its_calls() {
    for example in ["01-files", "04-text", "05-modules"] {
        let root = root();
        let sent = launch(json!({
            "program": root.join(format!("Documentation/examples/{example}.fipe")),
            "host": root.join("tests/fixtures/host"),
            "trace": root.join(format!("tests/fixtures/traces/{example}.txt")),
        }));
        assert_observes(&sent, example);
        assert_eq!(events(&sent).last().unwrap()["event"], "terminated");
    }
}

#[test]
fn every_scripted_session_ends_as_its_trace_fixture_says() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sessions");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_string()))
        .collect();
    names.sort();
    assert!(names.len() >= 6, "{names:?}");
    for name in names {
        let script = script(&name);
        let example = script["example"].as_str().unwrap();
        let sent = drive(script["requests"].as_array().unwrap());
        for message in sent.iter().filter(|m| m["type"] == "response") {
            assert_eq!(message["success"], true, "{name}: {message}");
        }
        assert_observes(&sent, example);
        let stopped =
            events(&sent).into_iter().find(|e| e["event"] == "stopped");
        if script["ends"] == "exception" {
            let stopped = stopped.expect("a stopped event");
            assert_eq!(stopped["body"]["reason"], "exception", "{name}");
            let description = format!(
                "{}\n",
                stopped["body"]["description"].as_str().unwrap()
            );
            assert_eq!(
                &description,
                expected(example).console.last().unwrap(),
                "{name}"
            );
        } else {
            assert!(stopped.is_none(), "{name}: {stopped:?}");
            assert_eq!(events(&sent).last().unwrap()["event"], "terminated");
        }
    }
}

#[test]
fn scripted_json_escapes_windows_root_paths_without_changing_them() {
    let root = r#"C:\Users\名\a"quoted""#;
    let fixture =
        r#"{"program":"${ROOT}/main.fipe","outputs":"trace of ${ROOT}"}"#;
    let decoded: Value =
        serde_json::from_str(&substituted(fixture, root)).unwrap();
    assert_eq!(decoded["program"], format!("{root}/main.fipe"));
    assert_eq!(decoded["outputs"], format!("trace of {root}"));
}

#[test]
fn replay_labels_lexical_causes_and_keeps_recorded_messages_verbatim() {
    let dir = scratch("trace-words");
    let program = dir.join("owner.fipe");
    let host = dir.join("host");
    let trace = dir.join("calls.txt");
    std::fs::create_dir(&host).unwrap();
    std::fs::write(host.join("extra.fipe"), "pub ping: () -> ()\n").unwrap();
    std::fs::write(&program, "use extra\nextra.ping ()\n").unwrap();
    for (reply, detail) in [
        (
            r#""unfinished"#,
            r#"cannot read "\"unfinished": error[LEX001] lex.unterminated-quote: unterminated quote"#,
        ),
        (
            r#""\q""#,
            r#"cannot read "\"\\q\"": error[LEX002] lex.bad-escape: invalid escape"#,
        ),
        (
            r#""\xff""#,
            r#"cannot read "\"\\xff\"": error[LEX003] lex.invalid-utf8: string is not valid UTF-8"#,
        ),
        (
            "\u{200b}",
            r#"cannot read "\u{200b}": error[LEX004] lex.stray: unexpected character '\u{200b}'"#,
        ),
        (
            r#"failure "error[LEX001] lex.unterminated-quote: value""#,
            "error[LEX001] lex.unterminated-quote: value",
        ),
        (r#"failure "left\nright""#, "left\nright"),
        (
            "1",
            "replay: the recorded reply does not fit the call's result",
        ),
    ] {
        std::fs::write(&trace, format!("call extra.ping (()) -> {reply}\n"))
            .unwrap();
        let sent = drive(&[
            json!({"seq":1,"type":"request","command":"launch",
                "arguments":{"program":program,"host":host,"trace":trace}}),
            json!({"seq":2,"type":"request","command":"configurationDone"}),
            json!({"seq":3,"type":"request","command":"exceptionInfo"}),
        ]);
        let stopped =
            &sent.iter().find(|m| m["event"] == "stopped").unwrap()["body"];
        let short = format!("host: {detail}");
        let line = format!(
            "fault in main at 2:1: error[RUN008] run.host: {}",
            fipe_semantic::decl::visible(&short)
        );
        assert_eq!(stopped["description"], line);
        assert_eq!(stopped["text"], short);
        let info = &sent.last().unwrap()["body"];
        assert_eq!(info["description"], line);
        assert_eq!(info["details"]["message"], short);
        assert_eq!(
            outputs(&sent, "console")[0],
            format!("call extra.ping (()) -> failure {detail:?}\n")
        );
    }
    std::fs::write(&trace, "# A trace\ncall extra.ping (())\n").unwrap();
    let (response, events) =
        refused_launch(json!({"program":program,"host":host,"trace":trace}));
    assert_eq!(
        response["message"],
        "trace line 2: error[CLI119] cli.dap.trace-reply: no reply"
    );
    assert!(events.is_empty());
}
