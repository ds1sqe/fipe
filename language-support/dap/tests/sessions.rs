//! Scripted sessions: requests in, responses and events out, through
//! the session the binary runs, and once through the binary over stdio.
use fipe_dap::{
    protocol::{self, Incoming},
    session::{Control, Session},
};
use serde_json::{json, Value};
use std::{
    io::{BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

mod common;

use common::{expected, root};

// Keep sibling spawns from inheriting the reader being deliberately closed.
static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn substituted(text: &str, root: &str) -> String {
    let encoded = serde_json::to_string(root).unwrap();
    text.replace("${ROOT}", &encoded[1..encoded.len() - 1])
}

/// The scripted session `tests/sessions/<name>.json`.
fn script(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/sessions")
        .join(format!("{name}.json"));
    serde_json::from_str(&substituted(
        &std::fs::read_to_string(path).unwrap(),
        root().to_str().unwrap(),
    ))
    .unwrap()
}

/// Every message the session sends for `requests`, in order.
fn drive(requests: &[Value]) -> Vec<Value> {
    let mut session = Session::default();
    let mut sent = Vec::new();
    for request in requests {
        let control = session.handle(request);
        session.settle();
        sent.extend(session.out.take());
        if control == Control::Exit {
            break;
        }
    }
    sent
}

fn events(sent: &[Value]) -> Vec<&Value> {
    sent.iter().filter(|m| m["type"] == "event").collect()
}

/// The text of the output events of `category`: `console` for the
/// trace's lines, `stdout` and `stderr` for the program's output.
fn outputs<'a>(sent: &'a [Value], category: &str) -> Vec<&'a str> {
    events(sent)
        .into_iter()
        .filter(|e| e["event"] == "output" && e["body"]["category"] == category)
        .map(|e| e["body"]["output"].as_str().unwrap())
        .collect()
}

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

fn launch(arguments: Value) -> Vec<Value> {
    let mut launch =
        json!({ "seq": 2, "type": "request", "command": "launch" });
    launch["arguments"] = arguments;
    drive(&[
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        launch,
        json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
    ])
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
            && description.contains("no recorded call"),
        "{description}"
    );
}

#[test]
fn a_launch_without_a_trace_runs_live_on_the_std_host() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("live");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("live.fipe");
    std::fs::write(
        &program,
        "use cli\n\"first\"\n\"written\\n\" | put ./live.txt\ncli.args | join \" \"\n\
         s => Err (s | text.trim)\n",
    )
    .unwrap();
    let sent = launch(json!({
        "program": program,
        "cwd": dir,
        "args": ["a", "b"],
        "input": " in \n",
    }));
    for message in sent.iter().filter(|m| m["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    assert_eq!(outputs(&sent, "stdout").concat(), "first\na b\n");
    assert_eq!(outputs(&sent, "stderr").concat(), "in\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("live.txt")).unwrap(),
        "written\n"
    );
    let exited = events(&sent)
        .into_iter()
        .find(|e| e["event"] == "exited")
        .expect("an exited event");
    assert_eq!(exited["body"]["exitCode"], 1);
    let console = outputs(&sent, "console");
    assert!(console[0].starts_with("call commands.read"), "{console:?}");
    assert_eq!(console.last().copied(), Some("value Err \"in\"\n"));
    // A write outside the roots is refused; input the program cannot
    // take fails the launch before any effect.
    std::fs::write(&program, "\"x\" | put ../escape.txt\n").unwrap();
    let sent = launch(json!({ "program": program, "cwd": dir }));
    let stopped = events(&sent)
        .into_iter()
        .find(|e| e["event"] == "stopped")
        .expect("a stopped event");
    assert_eq!(stopped["body"]["reason"], "exception");
    assert!(
        stopped["body"]["description"]
            .as_str()
            .unwrap()
            .ends_with("host: ../escape.txt is outside the write roots"),
        "{stopped}"
    );
    assert!(!dir.join("../escape.txt").exists());
    std::fs::write(&program, "n => n + 1\n").unwrap();
    let sent = launch(json!({ "program": program, "cwd": dir, "input": "x" }));
    let response = sent
        .iter()
        .find(|m| m["command"] == "launch")
        .expect("a launch response");
    assert_eq!(response["success"], false);
    assert!(
        response["message"]
            .as_str()
            .unwrap()
            .contains("host input enters only a String or Vec<U8> spot"),
        "{response}"
    );
}

/// The launch response of a session over `arguments`, and its events.
fn refused_launch(arguments: Value) -> (Value, Vec<Value>) {
    let sent = launch(arguments);
    let response = sent
        .iter()
        .find(|m| m["command"] == "launch")
        .expect("a launch response")
        .clone();
    let events = events(&sent).into_iter().cloned().collect();
    (response, events)
}

#[test]
fn a_run_the_gate_refuses_fails_its_launch_why_before_any_effect() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("unproved.fipe");
    std::fs::write(
        &program,
        "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\n\
         put ./touched \"x\"\nn = len (show (B 1))\n\
         count: String -> Integer = s => len s\ncount\n",
    )
    .unwrap();
    let (response, events) = refused_launch(
        json!({ "program": program, "cwd": dir, "input": "in" }),
    );
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        format!(
            "the run is not admitted for {}: admission cannot follow \
             every host call this code may make",
            program.display()
        )
    );
    assert!(events.is_empty(), "{events:?}");
    assert!(!dir.join("touched").exists());
}

#[test]
fn a_refusal_in_a_module_with_a_short_entry_names_only_the_run_context() {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused-short-module");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("entry.fipe");
    std::fs::write(
        &program,
        r#"use m
put ./touched "x"
greeting = "hello from the entry file, a line long enough to cover the span"
m.n 1
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("m.fipe"),
        r#"# A module whose function the gate cannot prove.
pub type B<T>: Show { pub v: T }
impl B<a>: Show { show = self => "b" }
pub n: Integer -> Integer = k => (len (show (B 1))) + k
"#,
    )
    .unwrap();
    let (response, events) =
        refused_launch(json!({ "program": program, "cwd": dir }));
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        format!(
            "the run is not admitted for {}: admission cannot follow every host call this code may make",
            program.display()
        )
    );
    assert!(events.is_empty(), "{events:?}");
    assert!(!dir.join("touched").exists());
}

#[test]
fn a_refusal_in_a_module_with_a_long_entry_names_only_the_run_context() {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("refused-long-module");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("entry.fipe");
    std::fs::write(
        &program,
        r#"use m
put ./touched "x"
greeting = "hello from the entry file"
# The entry does nothing the gate refuses; the unproved call is in m.fipe.
farewell = "goodbye from the entry file, on a line of its own"
total = 1 + 2 + 3 + 4 + 5 + 6 + 7 + 8 + 9
m.n 1
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("m.fipe"),
        r#"# A module whose function the gate cannot prove.
pub type B<T>: Show { pub v: T }
impl B<a>: Show { show = self => "b" }
pub n: Integer -> Integer = k => (len (show (B 1))) + k
"#,
    )
    .unwrap();
    let (response, events) =
        refused_launch(json!({ "program": program, "cwd": dir }));
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        format!(
            "the run is not admitted for {}: admission cannot follow every host call this code may make",
            program.display()
        )
    );
    assert!(events.is_empty(), "{events:?}");
    assert!(!dir.join("touched").exists());
}

#[test]
fn a_live_run_binds_only_what_the_std_host_implements() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("unbound");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("host")).unwrap();
    std::fs::write(dir.join("host/extra.fipe"), "pub ping: () -> ()\n")
        .unwrap();
    let program = dir.join("ping.fipe");
    std::fs::write(&program, "use extra\nextra.ping ()\n").unwrap();
    // Live, the std host's profile has no entry for `extra.ping`.
    let (response, sent) = refused_launch(
        json!({ "program": program, "host": dir.join("host"), "cwd": dir }),
    );
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        format!(
            "the run is not admitted for {}: the host does not implement this member",
            program.display()
        )
    );
    assert!(sent.is_empty(), "{sent:?}");
    // Replayed, every declared member has an entry: the trace answers.
    std::fs::write(dir.join("trace.txt"), "call extra.ping (()) -> ()\n")
        .unwrap();
    let sent = launch(json!({
        "program": program,
        "host": dir.join("host"),
        "trace": dir.join("trace.txt"),
    }));
    assert_eq!(
        outputs(&sent, "console"),
        ["call extra.ping (()) -> ()\n", "value ()\n"]
    );
    assert_eq!(events(&sent).last().unwrap()["event"], "terminated");
    // A std member the host directory redeclares keeps the std host's
    // own declaration live: the launch is refused before the call.
    std::fs::write(dir.join("host/cli.fipe"), "pub args: Integer\n").unwrap();
    let program = dir.join("args.fipe");
    std::fs::write(&program, "use cli\ncli.args\n").unwrap();
    let (response, sent) = refused_launch(
        json!({ "program": program, "host": dir.join("host"), "cwd": dir }),
    );
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        format!(
            "the run is not admitted for {}: the host's handler does not \
             fit this member's declaration",
            program.display()
        )
    );
    assert!(sent.is_empty(), "{sent:?}");
}

#[test]
fn a_budget_too_small_stops_as_an_exception() {
    let root = root();
    let sent = launch(json!({
        "program": root.join("Documentation/examples/02-outcomes.fipe"),
        "host": root.join("tests/fixtures/host"),
        "trace": root.join("tests/fixtures/traces/02-outcomes.txt"),
        "budget": 5,
    }));
    let stopped = events(&sent)
        .into_iter()
        .find(|e| e["event"] == "stopped")
        .expect("a stopped event");
    assert_eq!(stopped["body"]["reason"], "exception");
    assert!(
        stopped["body"]["text"].as_str().unwrap().contains("budget"),
        "{stopped}"
    );
}

#[test]
fn a_program_that_does_not_check_fails_its_launch() {
    let dir =
        std::env::temp_dir().join(format!("fipe-dap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("bad.fipe");
    std::fs::write(&program, "x = 1 +\n").unwrap();
    let sent = launch(json!({ "program": program }));
    let response = sent
        .iter()
        .find(|m| m["command"] == "launch")
        .expect("a launch response");
    assert_eq!(response["success"], false);
    assert!(
        response["message"]
            .as_str()
            .unwrap()
            .contains("does not check"),
        "{response}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unknown_request_is_refused() {
    let sent =
        drive(&[json!({ "seq": 1, "type": "request", "command": "goto" })]);
    assert_eq!(sent[0]["success"], false);
    assert_eq!(sent[0]["message"], "unsupported: goto");
}

#[test]
fn the_binary_speaks_the_protocol_over_stdio() {
    let script = script("02-outcomes");
    let spawn = SPAWN.lock().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(spawn);
    let mut stdin = child.stdin.take().unwrap();
    for request in script["requests"].as_array().unwrap() {
        protocol::write(&mut stdin, request).unwrap();
    }
    stdin.flush().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut sent = Vec::new();
    while let Some(incoming) = protocol::read(&mut output).unwrap() {
        let Incoming::Message(message) = incoming else {
            panic!("the adapter sent a malformed frame: {incoming:?}")
        };
        sent.push(message);
    }
    assert!(child.wait().unwrap().success());
    // The binary reads requests while a program runs, so a request may
    // be answered between two of the run's events: compare the messages
    // without their order and sequence numbers.
    let unordered = |messages: Vec<Value>| {
        let mut texts: Vec<String> = messages
            .into_iter()
            .map(|mut message| {
                message.as_object_mut().unwrap().remove("seq");
                message.to_string()
            })
            .collect();
        texts.sort();
        texts
    };
    assert_eq!(
        unordered(sent),
        unordered(drive(script["requests"].as_array().unwrap()))
    );
}

#[test]
fn every_scripted_session_ends_as_its_trace_fixture_says() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/sessions");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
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

fn framed(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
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
        assert_eq!(response(seq)["message"], "no frame 424242");
    }
    assert_eq!(response(6)["success"], true);
}

#[test]
fn a_budget_that_is_not_a_natural_number_fails_the_launch() {
    let root = root();
    for budget in [json!(-5), json!("x"), json!(1.5)] {
        let sent = launch(json!({
            "program": root.join("Documentation/examples/02-outcomes.fipe"),
            "host": root.join("tests/fixtures/host"),
            "budget": budget,
        }));
        let response = sent.iter().find(|m| m["command"] == "launch").unwrap();
        assert_eq!(response["success"], false, "{budget}");
        assert!(
            response["message"]
                .as_str()
                .unwrap()
                .contains("natural number"),
            "{response}"
        );
    }
}

#[test]
fn command_discovery_finishes_before_reading_protocol_input() {
    for (args, code, version) in [
        (vec!["--version"], 0, true),
        (vec!["--help"], 0, false),
        (vec!["-h"], 0, false),
        (vec!["--version", "extra"], 1, false),
        (vec!["--help", "extra"], 1, false),
        (vec!["--unknown"], 1, false),
        (vec!["file.fipe"], 1, false),
    ] {
        let output = discovery(&args, true);
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        if version {
            assert_eq!(
                output.stdout,
                format!("fipe-dap {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
            );
            assert!(output.stderr.is_empty());
        } else if code == 0 {
            assert!(output.stdout.starts_with(b"usage: fipe-dap"));
            assert!(output.stderr.is_empty());
        } else {
            assert!(output.stdout.is_empty());
            assert!(output.stderr.starts_with(b"usage: fipe-dap"));
        }
    }
}

fn discovery(args: &[&str], keep_open: bool) -> std::process::Output {
    let spawn = SPAWN.lock().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(spawn);
    let _input = if keep_open {
        child.stdin.take()
    } else {
        drop(child.stdin.take());
        None
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= until {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("discovery waited for protocol input: {args:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn no_arguments_and_eof_still_exit_cleanly() {
    let output = discovery(&[], false);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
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

// File-backed output cannot block the child while its input is being rejected.
struct HeaderChild(std::process::Child);
impl Drop for HeaderChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn header_process(
    input: Vec<u8>,
    case: usize,
    closed_output: bool,
) -> (std::process::ExitStatus, Vec<u8>, String) {
    use std::{
        fs,
        io::Write as _,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("dap-headers-{}-{case}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let stdout = directory.join("stdout");
    let stderr = directory.join("stderr");
    let output_file = fs::File::create(&stdout).unwrap();
    let spawn = SPAWN.lock().unwrap();
    let output = if closed_output {
        Stdio::piped()
    } else {
        Stdio::from(output_file)
    };
    let mut child = HeaderChild(
        Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
            .stdin(Stdio::piped())
            .stdout(output)
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap(),
    );
    drop(child.0.stdout.take());
    drop(spawn);
    let mut stdin = child.0.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            let _ = writer.join().unwrap();
            panic!(
                "header child exceeded 10 seconds; output at {}",
                directory.display()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // Reap explicitly even though try_wait has already collected termination.
    assert_eq!(child.0.wait().unwrap(), status);
    if let Err(error) = writer.join().unwrap() {
        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
        ));
    }
    assert!(fs::metadata(&stdout).unwrap().len() <= 65536);
    assert!(fs::metadata(&stderr).unwrap().len() <= 65536);
    (
        status,
        fs::read(stdout).unwrap(),
        fs::read_to_string(stderr).unwrap(),
    )
}

#[test]
fn header_limits_end_the_real_adapter_before_later_requests() {
    let initialize = r#"{"seq":1,"type":"request","command":"initialize"}"#;
    let disconnect = r#"{"seq":2,"type":"request","command":"disconnect"}"#;
    let mut healthy = framed(initialize);
    healthy.extend(framed(disconnect));
    let (status, output, error) = header_process(healthy, 0, false);
    assert_eq!(status.code(), Some(0));
    assert!(error.is_empty());
    let mut read = std::io::Cursor::new(output);
    let mut commands = Vec::new();
    while let Some(Incoming::Message(message)) =
        protocol::read(&mut read).unwrap()
    {
        if message["type"] == "response" {
            commands.push(message["command"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(commands, ["initialize", "disconnect"]);
    let mut line = vec![b'x'; protocol::MAX_HEADER_LINE];
    line.push(b'\n');
    let many = b"X: x\n".repeat(protocol::MAX_HEADER_BYTES / 5 + 1);
    for (case, mut input) in [line, many].into_iter().enumerate() {
        input.extend(framed(initialize));
        let (status, output, error) = header_process(input, case + 1, false);
        assert_eq!(status.code(), Some(1));
        assert_eq!(
            error,
            if case == 0 {
                "fipe-dap: header line exceeds 8192 bytes\n"
            } else {
                "fipe-dap: headers exceed 32768 bytes\n"
            }
        );
        assert!(output.is_empty(), "later initialize must not execute");
    }
}

#[test]
fn a_closed_output_pipe_is_a_failed_adapter() {
    let input = framed(r#"{"seq":1,"type":"request","command":"initialize"}"#);
    let (status, output, error) = header_process(input, 3, true);
    assert_eq!(status.code(), Some(1));
    assert!(output.is_empty());
    assert!(error.starts_with("fipe-dap: "), "{error}");
}

#[test]
fn aliased_imports_ignore_an_unrelated_alias_named_source() {
    let directory =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("alias-roots");
    std::fs::create_dir_all(&directory).unwrap();
    let program = directory.join("main.fipe");
    std::fs::write(&program, "use original as alias\nuse alias.n\nn").unwrap();
    std::fs::write(directory.join("original.fipe"), "pub n = 7").unwrap();
    std::fs::write(directory.join("alias.fipe"), "this is invalid = = =")
        .unwrap();
    let sent = launch(
        json!({ "program": program, "cwd": directory, "budget": 10_000 }),
    );
    for message in sent.iter().filter(|message| message["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    assert_eq!(outputs(&sent, "stdout").concat(), "7\n");
}

#[test]
fn companion_directories_run_through_the_debugger() {
    let directory =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("companion-roots");
    std::fs::create_dir_all(directory.join("main/feature")).unwrap();
    let program = directory.join("main.fipe");
    std::fs::write(&program, "use self.feature\nfeature.helper.x").unwrap();
    std::fs::write(directory.join("main/feature.fipe"), "pub use self.helper")
        .unwrap();
    std::fs::write(directory.join("main/feature/helper.fipe"), "pub x = 7")
        .unwrap();
    std::fs::write(directory.join("feature.fipe"), "this is invalid = = =")
        .unwrap();
    let sent = launch(
        json!({ "program": program, "cwd": directory, "budget": 10_000 }),
    );
    for message in sent.iter().filter(|message| message["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    assert_eq!(outputs(&sent, "stdout").concat(), "7\n");
}

fn assert_compile_source_role(name: &str) {
    let directory = std::env::temp_dir().join(format!(
        "fipe-dap-compile-origin-{}-{name}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).unwrap();
    let helper = "\n\npub divide: Integer -> Integer = n => n / (n - n)\n";
    std::fs::write(directory.join(format!("{name}.fipe")), helper).unwrap();
    let entry = directory.join("entry.fipe");
    std::fs::write(&entry, format!("use {name}\nCompile ({name}.divide 7)\n"))
        .unwrap();
    let sent = launch(json!({ "program": entry }));
    let response = sent
        .iter()
        .find(|message| message["command"] == "launch")
        .unwrap();
    let message = response["message"].as_str().unwrap().to_owned();
    std::fs::remove_dir_all(directory).unwrap();
    assert_eq!(response["success"], false, "{response}");
    assert!(message.contains(&format!("in {name} at 3:43")), "{message}");
    assert!(message.contains("division by zero"), "{message}");
}

#[test]
fn compile_diagnostics_keep_file_main_separate_from_the_entry() {
    assert_compile_source_role("main");
}

#[test]
fn compile_diagnostics_keep_file_prelude_separate_from_builtin_prelude() {
    assert_compile_source_role("prelude");
}

/// A fresh directory under the test target for `name`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The Legacy sessions `fixtures/legacy-sessions.txt` records, as the
/// adapter before host profiles sent them: each `## name` heading and
/// one message per line, `${DIR}` and `${ROOT}` standing for the
/// session's directory and the repository.
fn recorded_legacy(dir: &str) -> Vec<(String, Vec<Value>)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/legacy-sessions.txt");
    let text = substituted(
        &std::fs::read_to_string(path).unwrap(),
        root().to_str().unwrap(),
    );
    let encoded = serde_json::to_string(dir).unwrap();
    let text = text.replace("${DIR}", &encoded[1..encoded.len() - 1]);
    let mut sessions: Vec<(String, Vec<Value>)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("## ") {
            sessions.push((name.to_string(), Vec::new()));
        } else {
            let message = serde_json::from_str(line).unwrap();
            sessions.last_mut().unwrap().1.push(message);
        }
    }
    sessions
}

/// Legacy launches, the profile left out or named, send what the
/// adapter sent before host profiles: live with a write, replayed,
/// over a host directory, stepped, refused, and `use std.env`.
#[test]
fn legacy_launches_send_the_recorded_sessions() {
    let dir = scratch("legacy-sessions");
    let live = dir.join("live.fipe");
    std::fs::write(
        &live,
        "use cli\n\"first\"\n\"written\\n\" | put ./live.txt\ncli.args | join \" \"\n\
         s => Err (s | text.trim)\n",
    )
    .unwrap();
    let env = dir.join("env.fipe");
    std::fs::write(&env, "use std.env\nenv.args ()\n").unwrap();
    let root = root();
    let example = root.join("Documentation/examples/02-outcomes.fipe");
    let trace = root.join("tests/fixtures/traces/02-outcomes.txt");
    let steps = [
        json!({ "seq": 4, "type": "request", "command": "threads" }),
        json!({ "seq": 5, "type": "request", "command": "stackTrace",
                "arguments": { "threadId": 1 } }),
        json!({ "seq": 6, "type": "request", "command": "next",
                "arguments": { "threadId": 1 } }),
        json!({ "seq": 7, "type": "request", "command": "continue",
                "arguments": { "threadId": 1 } }),
    ];
    let sessions = [
        (
            "live",
            json!({ "program": live, "cwd": dir, "args": ["a", "b"],
                    "input": " in \n" }),
            &[][..],
        ),
        ("replay", json!({ "program": example, "trace": trace }), &[]),
        (
            "host",
            json!({ "program": example, "trace": trace,
                    "host": root.join("tests/fixtures/host") }),
            &[],
        ),
        (
            "stepping",
            json!({ "program": example, "trace": trace, "stopOnEntry": true }),
            &steps[..],
        ),
        ("badargs", json!({ "program": live, "args": "x" }), &[]),
        ("noprog", json!({}), &[]),
        ("std-env", json!({ "program": env }), &[]),
        ("null", json!({ "program": env, "hostProfile": null }), &[]),
    ];
    let recorded = recorded_legacy(dir.to_str().unwrap());
    assert_eq!(recorded.len(), sessions.len());
    for ((name, arguments, more), (recorded_name, expected)) in
        sessions.into_iter().zip(recorded)
    {
        assert_eq!(name, recorded_name);
        let mut profiles = vec![arguments.clone()];
        // `host` takes no profile, and `null` names none.
        if !["host", "null"].contains(&name) {
            let mut named = arguments;
            named["hostProfile"] = json!("legacy");
            profiles.push(named);
        }
        for arguments in profiles {
            let mut requests = vec![
                json!({ "seq": 1, "type": "request", "command": "initialize",
                        "arguments": { "adapterID": "fipe" } }),
                json!({ "seq": 2, "type": "request", "command": "launch",
                        "arguments": arguments }),
                json!({ "seq": 3, "type": "request",
                        "command": "configurationDone" }),
            ];
            requests.extend_from_slice(more);
            assert_eq!(drive(&requests), expected, "{name}: {arguments}");
        }
    }
}

#[test]
fn a_standard_launch_answers_env_args_from_its_args() {
    let dir = scratch("standard-args");
    let program = dir.join("args.fipe");
    std::fs::write(&program, "use std.env\nenv.args ()\n").unwrap();
    let sent = launch(json!({
        "program": program,
        "hostProfile": "standard",
        "args": ["input.csv"],
    }));
    for message in sent.iter().filter(|m| m["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    assert_eq!(
        outputs(&sent, "console").last().copied(),
        Some("value Ok [\"input.csv\"]\n")
    );
    // Without args the list is known empty, as `fipe run` gives it.
    let sent = launch(json!({ "program": program, "hostProfile": "standard" }));
    assert_eq!(
        outputs(&sent, "console").last().copied(),
        Some("value Ok []\n")
    );
}

#[test]
fn profile_launch_arguments_are_refused_before_any_effect() {
    let dir = scratch("profile-refusals");
    let program = dir.join("args.fipe");
    std::fs::write(&program, "use std.env\nenv.args ()\n").unwrap();
    let root = root();
    for (arguments, message) in [
        (
            json!({ "program": program, "hostProfile": "standard",
                    "args": ["a\u{0}b"] }),
            "launch: the script's arguments: argument 0 contains NUL",
        ),
        (
            json!({ "program": program, "hostProfile": "standard",
                    "host": root.join("tests/fixtures/host") }),
            "launch: host and hostProfile are not accepted together",
        ),
        (
            json!({ "program": program, "hostProfile": "standard",
                    "allowWrite": [dir] }),
            "launch: allowWrite is not accepted with hostProfile standard",
        ),
        (
            json!({ "program": program, "hostProfile": "native" }),
            "launch: hostProfile is legacy, standard or none, not \"native\"",
        ),
    ] {
        let (response, events) = refused_launch(arguments);
        assert_eq!(response["success"], false, "{response}");
        assert_eq!(response["message"], message);
        assert!(events.is_empty(), "{events:?}");
    }
    let path = dir.join("path.fipe");
    std::fs::write(&path, "use std.path\n\"a\"\n").unwrap();
    let (response, _) = refused_launch(
        json!({ "program": path, "hostProfile": "none", "args": ["a"] }),
    );
    assert_eq!(
        response["message"],
        "launch: script arguments are not accepted with hostProfile none"
    );
}

#[test]
fn a_none_launch_does_not_check_use_std_env() {
    let dir = scratch("none-env");
    let program = dir.join("env.fipe");
    std::fs::write(&program, "use std.env\nenv.args ()\n").unwrap();
    let (response, events) =
        refused_launch(json!({ "program": program, "hostProfile": "none" }));
    assert_eq!(response["success"], false, "{response}");
    let message = response["message"].as_str().unwrap();
    assert!(message.contains("does not check"), "{message}");
    assert!(
        message.contains("the module exports no such name"),
        "{message}"
    );
    assert!(events.is_empty(), "{events:?}");
    // The path library runs under None.
    let path = dir.join("path.fipe");
    std::fs::write(
        &path,
        "use std.path\npath.parse \"a/b\" | {\n    Ok p => path.components p,\n    Err _ => []\n}\n",
    )
    .unwrap();
    let sent = launch(json!({ "program": path, "hostProfile": "none" }));
    assert_eq!(
        outputs(&sent, "console").last().copied(),
        Some("value [\"a\", \"b\"]\n")
    );
}

#[test]
fn a_standard_replay_answers_env_from_its_record() {
    let dir = scratch("standard-replay");
    let program = dir.join("env.fipe");
    std::fs::write(&program, "use std.env\nenv.args ()\nenv.get \"PATH\"\n")
        .unwrap();
    std::fs::write(
        dir.join("trace.txt"),
        "call environment.args (()) -> Ok [\"traced\"]\n\
         call environment.get (\"PATH\") -> Ok (Just \"recorded\")\n",
    )
    .unwrap();
    // PATH is set in the test's process; the replay never reads it.
    let sent = launch(json!({
        "program": program,
        "hostProfile": "standard",
        "trace": dir.join("trace.txt"),
        "args": ["live"],
    }));
    for message in sent.iter().filter(|m| m["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    let console = outputs(&sent, "console");
    assert_eq!(
        console.last().copied(),
        Some("value Ok (Just \"recorded\")\n"),
        "{console:?}"
    );
    assert!(
        console.iter().any(|line| line.contains("Ok [\"traced\"]")),
        "{console:?}"
    );
}

#[test]
fn a_relaunch_with_the_same_arguments_keeps_the_profile() {
    let dir = scratch("standard-relaunch");
    let program = dir.join("args.fipe");
    std::fs::write(&program, "use std.env\nenv.args ()\n").unwrap();
    let launch = json!({ "seq": 2, "type": "request", "command": "launch",
        "arguments": {
            "program": program,
            "hostProfile": "standard",
            "args": ["input.csv"],
        } });
    let done =
        json!({ "seq": 3, "type": "request", "command": "configurationDone" });
    // A client without a restart request launches again with the same
    // configuration.
    let sent = drive(&[
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        launch.clone(),
        done.clone(),
        launch,
        done,
    ]);
    for message in sent.iter().filter(|m| m["type"] == "response") {
        assert_eq!(message["success"], true, "{message}");
    }
    let values: Vec<&str> = outputs(&sent, "console")
        .into_iter()
        .filter(|line| line.starts_with("value "))
        .collect();
    assert_eq!(values, ["value Ok [\"input.csv\"]\n"; 2]);
}

/// The binary over stdio with a Standard program that sleeps, each
/// message it sends stamped when it arrives.
struct Sleeper {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    arrived: std::sync::mpsc::Receiver<(Instant, Value)>,
    seen: Vec<Value>,
    seq: u64,
}

impl Sleeper {
    /// Launch `time_effects.sleep` of `nanos` and configure it; the
    /// moment `configurationDone` was answered.
    fn launch(name: &str, nanos: u64) -> (Self, Instant) {
        let dir = scratch(name);
        let program = dir.join("sleep.fipe");
        std::fs::write(
            &program,
            format!("time_effects.sleep (time_types.Duration {nanos})\n"),
        )
        .unwrap();
        let spawn = SPAWN.lock().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_fipe-dap"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        drop(spawn);
        let stdin = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (stamp, arrived) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(Incoming::Message(message))) =
                protocol::read(&mut output)
            {
                if stamp.send((Instant::now(), message)).is_err() {
                    break;
                }
            }
        });
        let mut sleeper = Self {
            child,
            stdin,
            arrived,
            seen: Vec::new(),
            seq: 0,
        };
        sleeper.send("initialize", Value::Null);
        sleeper.send(
            "launch",
            json!({ "program": program, "hostProfile": "standard" }),
        );
        sleeper.send("configurationDone", Value::Null);
        let (done, _) = sleeper.until(|m| m["command"] == "configurationDone");
        (sleeper, done)
    }

    /// Send a request; the moment it was sent.
    fn send(&mut self, command: &str, arguments: Value) -> Instant {
        self.seq += 1;
        let mut request =
            json!({ "seq": self.seq, "type": "request", "command": command });
        request["arguments"] = arguments;
        protocol::write(&mut self.stdin, &request).unwrap();
        self.stdin.flush().unwrap();
        Instant::now()
    }

    /// The first message `matches` takes, and its arrival. The bound
    /// only catches a hung adapter: checking over the Standard library
    /// takes seconds in a debug build.
    fn until(&mut self, matches: impl Fn(&Value) -> bool) -> (Instant, Value) {
        loop {
            let (at, message) = self
                .arrived
                .recv_timeout(Duration::from_secs(120))
                .expect("the adapter answers");
            self.seen.push(message.clone());
            if matches(&message) {
                return (at, message);
            }
        }
    }

    /// Every message sent so far.
    fn seen(&mut self) -> &[Value] {
        while let Ok((_, message)) = self.arrived.try_recv() {
            self.seen.push(message);
        }
        &self.seen
    }

    /// Disconnect; whether the adapter exited cleanly.
    fn disconnect(mut self) -> bool {
        self.send("disconnect", Value::Null);
        drop(self.stdin);
        self.child.wait().unwrap().success()
    }
}

fn sleep_line(message: &Value) -> bool {
    message["body"]["category"] == "console"
        && message["body"]["output"]
            .as_str()
            .is_some_and(|line| line.starts_with("call time_effects.sleep"))
}

#[test]
fn terminate_ends_a_live_sleep_at_once() {
    let (mut sleeper, done) =
        Sleeper::launch("terminate-sleep", 10_000_000_000);
    std::thread::sleep(Duration::from_millis(100));
    let sent = sleeper.send("terminate", Value::Null);
    let (at, _) = sleeper.until(|m| m["event"] == "terminated");
    let took = at.duration_since(sent);
    assert!(took <= Duration::from_millis(50), "{took:?}");
    let seen = sleeper.seen();
    let terminate = seen.iter().find(|m| m["command"] == "terminate").unwrap();
    assert_eq!(terminate["success"], true, "{terminate}");
    assert!(!seen.iter().any(sleep_line), "{seen:?}");
    assert!(seen.iter().any(|m| m["event"] == "exited"));
    assert!(sleeper.disconnect());
    assert!(done.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_pause_during_a_live_sleep_holds_its_reply_until_continue() {
    let (mut sleeper, done) = Sleeper::launch("pause-sleep", 300_000_000);
    std::thread::sleep(
        Duration::from_millis(50).saturating_sub(done.elapsed()),
    );
    let sent = sleeper.send("pause", Value::Null);
    let (at, stopped) = sleeper.until(|m| m["event"] == "stopped");
    assert_eq!(stopped["body"]["reason"], "pause");
    let took = at.duration_since(sent);
    assert!(took <= Duration::from_millis(50), "{took:?}");
    sleeper.send("stackTrace", json!({ "threadId": 1 }));
    let (_, trace) = sleeper.until(|m| m["command"] == "stackTrace");
    assert_eq!(trace["success"], true, "{trace}");
    assert_eq!(trace["body"]["stackFrames"][0]["name"], "main");
    // The timer finishes while paused; its reply waits.
    std::thread::sleep(
        Duration::from_millis(400).saturating_sub(done.elapsed()),
    );
    let seen = sleeper.seen();
    assert!(!seen.iter().any(sleep_line), "{seen:?}");
    let resumed = sleeper.send("continue", Value::Null);
    let (at, line) = sleeper.until(sleep_line);
    let took = at.duration_since(resumed);
    assert!(took <= Duration::from_millis(50), "{took:?}");
    let line = line["body"]["output"].as_str().unwrap();
    assert!(line.ends_with("-> Ok ()\n"), "{line}");
    sleeper.until(|m| m["event"] == "terminated");
    assert!(sleeper.disconnect());
}

#[test]
fn disconnect_during_a_live_sleep_ends_the_adapter() {
    let (sleeper, _) = Sleeper::launch("disconnect-sleep", 10_000_000_000);
    std::thread::sleep(Duration::from_millis(50));
    let began = Instant::now();
    assert!(sleeper.disconnect());
    let took = began.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
}
