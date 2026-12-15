//! Malformed frames, invalid requests and protocol recovery.

use super::*;

#[test]
fn an_unknown_request_is_refused() {
    let sent =
        drive(&[json!({ "seq": 1, "type": "request", "command": "goto" })]);
    assert_eq!(sent[0]["success"], false);
    assert_eq!(sent[0]["message"], "unsupported: goto");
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
    assert_eq!(response["message"], "a request needs a command");
}
