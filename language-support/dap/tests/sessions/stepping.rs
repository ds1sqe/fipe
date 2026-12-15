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
            && description.contains("no recorded call"),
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
        assert_eq!(response(seq)["message"], "no frame 424242");
    }
    assert_eq!(response(6)["success"], true);
}
