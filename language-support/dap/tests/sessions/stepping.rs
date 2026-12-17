//! Stepping messages, stops, frame inspection and client coordinates.

use super::*;

#[test]
fn a_fault_stops_with_reason_exception_at_its_location() {
    // A trace that records no call: the first host call Faults.
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let root = root();
    let sent = launch(json!({
        "program": root.join("Documentation/examples/02-outcomes.fipe"),
        "host": root.join("tests/fixtures/host"),
        "trace": fixtures.join("fault.txt"),
    }));
    let stopped = events(&sent)
        .into_iter()
        .find(|e| e["event"] == "stopped")
        .expect("a stopped event");
    assert_eq!(stopped["body"]["reason"], "exception");
    assert_eq!(stopped["body"]["threadId"], 1);
    let description = stopped["body"]["description"].as_str().unwrap();
    assert!(
        description.starts_with("fault in main at ")
            && description.contains(
                "error[RUN008] run.host: host: replay: no recorded call"
            ),
        "{description}"
    );
}

#[test]
fn continuing_after_a_fault_ends_the_run() {
    let root = root();
    let mut requests = vec![
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        json!({ "seq": 2, "type": "request", "command": "launch", "arguments": {
            "program": root.join("language-support/dap/tests/fixtures/fault.fipe"),
            "host": root.join("tests/fixtures/host"),
            "trace": root.join("language-support/dap/tests/fixtures/fault.txt"),
        }}),
        json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
    ];
    requests.push(json!({ "seq": 4, "type": "request", "command": "continue",
        "arguments": { "threadId": 1 } }));
    let sent = drive(&requests);
    let resumed = sent.iter().find(|m| m["command"] == "continue").unwrap();
    assert_eq!(resumed["success"], true, "{resumed}");
    let names: Vec<&str> = events(&sent)
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(
        names[names.len() - 2..],
        ["exited", "terminated"],
        "{names:?}"
    );
    let exited = events(&sent)
        .into_iter()
        .find(|e| e["event"] == "exited")
        .unwrap();
    assert_eq!(exited["body"]["exitCode"], 1);
}

#[test]
fn a_client_counting_from_zero_gets_its_own_numbers() {
    let root = root();
    let program = root.join("Documentation/examples/02-outcomes.fipe");
    let sent = drive(&[
        json!({ "seq": 1, "type": "request", "command": "initialize",
            "arguments": { "linesStartAt1": false, "columnsStartAt1": false } }),
        json!({ "seq": 2, "type": "request", "command": "launch", "arguments": {
            "program": program,
            "host": root.join("tests/fixtures/host"),
            "trace": root.join("tests/fixtures/traces/02-outcomes.txt"),
        }}),
        // The `|:` at 1-based 7:20.
        json!({ "seq": 3, "type": "request", "command": "setBreakpoints",
            "arguments": { "source": { "path": program },
                "breakpoints": [{ "line": 6, "column": 19 }] } }),
        json!({ "seq": 4, "type": "request", "command": "breakpointLocations",
            "arguments": { "source": { "path": program }, "line": 6 } }),
        json!({ "seq": 5, "type": "request", "command": "configurationDone" }),
        json!({ "seq": 6, "type": "request", "command": "stackTrace",
            "arguments": { "threadId": 1 } }),
    ]);
    let answer = |command: &str| {
        sent.iter().find(|m| m["command"] == command).unwrap()["body"].clone()
    };
    let breakpoint = &answer("setBreakpoints")["breakpoints"][0];
    assert_eq!(breakpoint["verified"], true, "{breakpoint}");
    assert_eq!(
        (&breakpoint["line"], &breakpoint["column"]),
        (&json!(6), &json!(19))
    );
    let locations = answer("breakpointLocations");
    assert!(
        locations["breakpoints"]
            .as_array()
            .unwrap()
            .contains(&json!({ "line": 6, "column": 19 })),
        "{locations}"
    );
    let top = &answer("stackTrace")["stackFrames"][0];
    assert_eq!(
        (&top["line"], &top["column"]),
        (&json!(6), &json!(19)),
        "{top}"
    );
}

#[test]
fn a_frame_that_does_not_exist_is_refused() {
    let root = root();
    let program = root.join("Documentation/examples/02-outcomes.fipe");
    let sent = drive(&[
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        json!({ "seq": 2, "type": "request", "command": "launch", "arguments": {
            "program": program,
            "host": root.join("tests/fixtures/host"),
            "trace": root.join("tests/fixtures/traces/02-outcomes.txt"),
            "stopOnEntry": true,
        }}),
        json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
        json!({ "seq": 4, "type": "request", "command": "scopes",
            "arguments": { "frameId": 424_242 } }),
        json!({ "seq": 5, "type": "request", "command": "evaluate",
            "arguments": { "expression": "x", "frameId": 424_242 } }),
        json!({ "seq": 6, "type": "request", "command": "scopes",
            "arguments": { "frameId": 0 } }),
    ]);
    let response =
        |seq: u64| sent.iter().find(|m| m["request_seq"] == seq).unwrap();
    for seq in [4, 5] {
        assert_eq!(response(seq)["success"], false);
        assert_eq!(
            response(seq)["message"],
            "error[CLI095] cli.dap.frame: no frame 424242"
        );
    }
    assert_eq!(response(6)["success"], true);
}

/// Send one numbered request and collect all messages up to the next stop.
fn request(
    session: &mut Session,
    seq: u64,
    command: &str,
    args: Value,
) -> Vec<Value> {
    let mut request = json!({
        "seq": seq, "type": "request", "command": command,
    });
    request["arguments"] = args;
    assert_eq!(session.handle(&request), Control::Continue);
    session.settle();
    let messages = session.out.take();
    assert!(
        messages
            .iter()
            .any(|m| m["request_seq"] == seq && m["success"] == true),
        "{request}: {messages:?}"
    );
    messages
}

#[test]
fn a_default_pipe_keeps_its_input_when_its_stage_enters_the_defining_module() {
    let dir = scratch("default-pipe");
    let program = dir.join("main.fipe");
    let module = dir.join("helper.fipe");
    std::fs::write(&program, "use helper\nhelper.Pick 7\n").unwrap();
    // The caller evaluates the default. Its inline stage has a frame
    // of its own in helper, where a breakpoint can see the pipe.
    let source = "pub type Pick { pub x: Integer, pub y: Maybe<Integer> = (Just x |: (n => n + 1)) }\n";
    std::fs::write(&module, source).unwrap();
    let column = source.find("|:").unwrap() + 1;
    let mut session = Session::default();
    request(&mut session, 1, "initialize", json!({"adapterID": "fipe"}));
    request(
        &mut session,
        2,
        "launch",
        json!({"program": program, "cwd": dir}),
    );
    request(
        &mut session,
        3,
        "setBreakpoints",
        json!({
            "source": {"path": module}, "breakpoints": [{"line": 1, "column": column}],
        }),
    );
    let stop = request(&mut session, 4, "configurationDone", json!({}));
    assert!(
        stop.iter()
            .any(|m| m["event"] == "stopped"
                && m["body"]["reason"] == "breakpoint"),
        "{stop:?}"
    );
    let scopes = request(&mut session, 5, "scopes", json!({"frameId": 0}));
    let pipe = scopes[0]["body"]["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scope| scope["name"] == "Pipe")
        .expect("Pipe scope");
    let values = request(
        &mut session,
        6,
        "variables",
        json!({
            "variablesReference": pipe["variablesReference"],
        }),
    );
    let items: Vec<_> = values[0]["body"]["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["name"].as_str().unwrap(), v["value"].as_str().unwrap()))
        .collect();
    assert_eq!(
        items,
        [
            ("mark", "|:"),
            ("in", "Just 7"),
            ("side", "good"),
            ("stage", "runs"),
            ("out", "not yet")
        ]
    );
}

#[test]
fn line_stepping_sends_the_recorded_responses_and_events() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/stepping.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let mut recorded = text.lines();
    for name in [
        "01-files",
        "02-outcomes",
        "03-types",
        "04-text",
        "05-modules",
    ] {
        assert_eq!(recorded.next().unwrap(), format!("## {name}"));
        let program =
            root().join(format!("Documentation/examples/{name}.fipe"));
        let lines = std::fs::read_to_string(&program).unwrap().lines().count();
        let every: Vec<Value> =
            (1..=lines).map(|line| json!({"line": line})).collect();
        let mut session = Session::default();
        let mut seq = 0;
        let mut send = |command, args| {
            seq += 1;
            let messages = request(&mut session, seq, command, args);
            for message in &messages {
                let expected: Value = serde_json::from_str(
                    recorded.next().expect("recorded message"),
                )
                .unwrap();
                assert_eq!(message, &expected, "{name}: request {seq}");
            }
            messages.iter().any(|m| {
                m["event"] == "terminated"
                    || (m["event"] == "stopped"
                        && m["body"]["reason"] == "exception")
            })
        };
        send("initialize", json!({"adapterID": "fipe"}));
        send(
            "launch",
            json!({
                "program": program,
                "host": root().join("tests/fixtures/host"),
                "trace": root().join(format!("tests/fixtures/traces/{name}.txt")),
            }),
        );
        send(
            "setBreakpoints",
            json!({"source": {"path": program}, "breakpoints": every}),
        );
        let mut ended = send("configurationDone", json!({}));
        while !ended {
            ended = send("next", json!({"threadId": 1}));
        }
    }
    assert_eq!(recorded.next(), None);
}

#[test]
fn a_large_zero_based_coordinate_leaves_the_next_request_available() {
    let program = scratch("coordinates").join("entry.fipe");
    std::fs::write(&program, "[11] | sort\n").unwrap();
    let max = i64::MAX;
    let sent = drive(&[
        json!({"type":"request","command":"initialize","seq":1,
            "arguments":{"linesStartAt1":false,"columnsStartAt1":false}}),
        json!({"type":"request","command":"launch","seq":2,"arguments":{"program":program}}),
        json!({"type":"request","command":"setBreakpoints","seq":3,
            "arguments":{"source":{"path":program},"breakpoints":[
                {"line":max},{"line":0,"column":max},{"line":0,"column":5,"endLine":max,"endColumn":max}]}}),
        json!({"type":"request","command":"breakpointLocations","seq":4,
            "arguments":{"source":{"path":program},"line":max,"column":max,"endLine":max,"endColumn":max}}),
        json!({"type":"request","command":"threads","seq":5}),
    ]);
    let marks = &sent[3]["body"]["breakpoints"];
    assert_eq!(
        marks[0],
        json!({"id":1,"line":0,"verified":false,
        "message":"error[CLI103] cli.dap.break-line: the breakpoint needs a positive source line"})
    );
    assert_eq!(
        marks[1],
        json!({"id":2,"line":0,"verified":false,
        "message":"error[CLI104] cli.dap.break-column: the pipe position needs a positive source line and column"})
    );
    assert_eq!(
        marks[2],
        json!({"id":3,"line":0,"column":5,"verified":true})
    );
    assert_eq!(sent[4]["body"]["breakpoints"], json!([]));
    assert_eq!(sent[5]["request_seq"], 5);
    assert_eq!(sent[5]["success"], true);
}
