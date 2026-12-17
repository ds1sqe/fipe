//! Malformed frames, invalid requests and protocol recovery.

use super::*;

#[test]
fn an_unknown_request_is_refused() {
    let sent =
        drive(&[json!({ "seq": 1, "type": "request", "command": "goto" })]);
    assert_eq!(sent[0]["success"], false);
    assert_eq!(
        sent[0]["message"],
        "error[CLI090] cli.dap.unsupported: unsupported: goto"
    );
}

/// The messages the binary sends for raw `input`, until it exits.
fn over_stdio(input: &[u8]) -> (Vec<Value>, bool) {
    let spawn = SPAWN.lock().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(spawn);
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input).unwrap();
    drop(stdin);
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut sent = Vec::new();
    while let Some(Incoming::Message(message)) =
        protocol::read(&mut output).unwrap()
    {
        sent.push(message);
    }
    (sent, child.wait().unwrap().success())
}

#[test]
fn malformed_frames_are_reported_and_the_session_goes_on() {
    let initialize = r#"{"seq":1,"type":"request","command":"initialize"}"#;
    let disconnect = r#"{"seq":2,"type":"request","command":"disconnect"}"#;
    let mut input = framed("{not json");
    input.extend(b"Content-Type: application/json\r\n\r\n");
    input.extend(framed(initialize));
    input.extend(framed(disconnect));
    let (sent, clean) = over_stdio(&input);
    assert!(clean);
    let important = outputs(&sent, "important");
    assert_eq!(important.len(), 2, "{sent:?}");
    assert!(important[0].contains("not JSON"), "{important:?}");
    assert!(important[1].contains("Content-Length"), "{important:?}");
    let commands: Vec<&Value> = sent
        .iter()
        .filter(|m| m["type"] == "response")
        .map(|m| &m["command"])
        .collect();
    assert_eq!(commands, ["initialize", "disconnect"]);
}

#[test]
fn a_length_too_long_to_read_is_reported_not_allocated() {
    let mut input =
        framed(r#"{"seq":1,"type":"request","command":"initialize"}"#);
    input.extend(b"Content-Length: 18446744073709551615\r\n\r\n{}");
    let (sent, clean) = over_stdio(&input);
    assert!(clean);
    assert_eq!(sent[0]["command"], "initialize");
    let important = outputs(&sent, "important");
    assert!(
        important.len() == 1 && important[0].contains("longer than"),
        "{sent:?}"
    );
}

#[test]
fn a_message_that_is_not_a_request_is_answered() {
    let sent = drive(&[json!([1, 2]), json!({ "seq": 7, "type": "request" })]);
    assert!(outputs(&sent, "important")[0].contains("request object"));
    let response = sent.iter().find(|m| m["type"] == "response").unwrap();
    assert_eq!(response["request_seq"], 7);
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        "error[CLI089] cli.dap.command: a request needs a command"
    );
}

#[test]
fn the_reader_reports_one_reason_per_frame_and_answers_the_next_request() {
    let mut input = b"X: field\r\n\r\nContent-Length: text\r\n\r\n".to_vec();
    input.extend(framed("{"));
    input.extend(framed("[]"));
    input.extend(framed(
        r#"{"type":"request","seq":202,"command":"threads"}"#,
    ));
    input.extend(framed(
        r#"{"type":"request","seq":105,"command":"disconnect"}"#,
    ));
    let (sent, clean) = over_stdio(&input);
    assert!(clean);
    assert_eq!(sent.len(), 6);
    for (message, id) in
        sent.iter().zip(["CLI084", "CLI085", "CLI087", "CLI088"])
    {
        assert_eq!(message["event"], "output");
        assert_eq!(message["body"]["category"], "important");
        let line = message["body"]["output"].as_str().unwrap();
        assert_eq!(line.matches("error[").count(), 1);
        assert!(line.starts_with(&format!(
            "ignored a malformed message: error[{id}] cli.dap."
        )));
    }
    assert_eq!(sent[4]["seq"], 5);
    assert_eq!(sent[4]["request_seq"], 202);
    assert_eq!(sent[4]["success"], true);
    assert_eq!(sent[5]["request_seq"], 105);
    assert_eq!(sent[5]["success"], true);
}

#[test]
fn errors_before_and_after_launch_keep_the_command_and_request_id() {
    let dir = scratch("request-order");
    let program = dir.join("run.fipe");
    std::fs::write(&program, "42\n").unwrap();
    let sent = drive(&[
        json!({"type":"request","seq":37,"command":"stackTrace"}),
        json!({"type":"request","seq":42,"command":"launch","arguments":{"program":program}}),
        json!({"type":"request","seq":18,"command":"next"}),
        json!({"type":"request","seq":1,"command":"pause"}),
        json!({"type":"request","seq":2,"command":"exceptionInfo"}),
        json!({"type":"request","seq":3,"command":"scopes"}),
        json!({"type":"request","seq":6,"command":"name\nπ\u{2029}"}),
        json!({"type":"request","seq":9,"command":"configurationDone"}),
        json!({"type":"request","seq":71,"command":"threads"}),
    ]);
    for (id, command, code) in [
        (37, "stackTrace", "CLI091"),
        (18, "next", "CLI093"),
        (1, "pause", "CLI092"),
        (2, "exceptionInfo", "CLI099"),
        (3, "scopes", "CLI094"),
        (6, "name\nπ\u{2029}", "CLI090"),
    ] {
        let response = sent.iter().find(|m| m["request_seq"] == id).unwrap();
        assert_eq!(response["command"], command);
        assert_eq!(response["success"], false);
        let message = response["message"].as_str().unwrap();
        assert!(message.starts_with(&format!("error[{code}] cli.dap.")));
        assert!(!message.contains(['\n', '\u{2029}']));
    }
    assert_eq!(outputs(&sent, "stdout"), ["42\n"]);
    assert_eq!(sent.last().unwrap()["request_seq"], 71);
    assert_eq!(sent.last().unwrap()["success"], true);
}

#[test]
fn only_a_named_source_replaces_its_breakpoints_when_counts_start_at_zero() {
    let program = scratch("position-counts").join("owner.fipe");
    std::fs::write(&program, "xs = [4, 2, 3]\nxs | sort\n").unwrap();
    for (lines, columns) in [(false, false), (false, true), (true, false)] {
        let line = 1 + u32::from(lines);
        let column = 3 + u32::from(columns);
        let markers = json!({"source":{"path":program},
            "breakpoints":[{"line":line,"column":column}]});
        let mut session = Session::default();
        let mut seq = 0;
        let mut ask = |command: &str, arguments: Value| {
            seq += 1;
            session.handle(&json!({"seq":seq,"type":"request","command":command,"arguments":arguments}));
            session.settle();
            let messages = session.out.take();
            assert_eq!(messages[0]["request_seq"], seq);
            assert_eq!(messages[0]["command"], command);
            messages
        };
        ask(
            "initialize",
            json!({"linesStartAt1":lines,"columnsStartAt1":columns}),
        );
        let shapes = [
            json!([]),
            json!([{"line":2}]),
            json!("text"),
            json!(true),
            json!(12),
            json!(3.8),
        ];
        for shape in &shapes {
            let reply = ask("setBreakpoints", shape.clone());
            assert_eq!(
                reply[0]["message"],
                "error[CLI091] cli.dap.launch: no program is launched"
            );
        }
        ask("launch", json!({"program":program}));
        let points = ask("setBreakpoints", markers.clone());
        assert_eq!(
            points[0]["body"]["breakpoints"],
            json!([{
                "id":1,"verified":true,"line":line,"column":column
            }])
        );
        for shape in shapes {
            let reply = ask("setBreakpoints", shape.clone());
            assert_eq!(reply[0]["success"], true);
            assert_eq!(reply[0]["body"]["breakpoints"], json!([]));
            let locations = ask("breakpointLocations", shape);
            assert_eq!(locations[0]["body"]["breakpoints"], json!([]));
        }
        let stopped = ask("configurationDone", json!({}));
        assert_eq!(
            stopped.last().unwrap()["body"]["hitBreakpointIds"],
            json!([1])
        );
        let stack = ask("stackTrace", json!({}));
        let frame = &stack[0]["body"]["stackFrames"][0];
        assert_eq!(frame["line"], line);
        assert_eq!(frame["column"], column + 2);
        let done = ask("continue", json!({}));
        assert_eq!(done.last().unwrap()["event"], "terminated");
        assert_eq!(ask("threads", json!({}))[0]["success"], true);

        ask("launch", json!({"program":program}));
        ask("setBreakpoints", markers);
        ask("setBreakpoints", json!({"source":{"path":program}}));
        let done = ask("configurationDone", json!({}));
        assert_eq!(done.last().unwrap()["event"], "terminated");
    }
}
