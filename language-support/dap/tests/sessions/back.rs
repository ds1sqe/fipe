//! Going back in a live run of the binary.

use super::{sleep::Sleeper as Adapter, *};

#[test]
fn a_live_run_goes_back_over_its_write_and_makes_it_once() {
    let dir = scratch("back");
    let program = dir.join("back.fipe");
    std::fs::write(
        &program,
        "\"first\"\n\
         log = text => {\n    append ./log.txt (bytes text)\n    len text\n}\n\
         share = n => {\n    left = n - (log \"asked\\n\")\n    n.div left\n}\n\
         share 6\n",
    )
    .unwrap();
    let mut adapter = Adapter::start(json!({ "program": program, "cwd": dir }));
    let stop = |adapter: &mut Adapter, command: &str| {
        adapter.send(command, json!({ "threadId": 1 }));
        let (_, stopped) = adapter.until(|m| m["event"] == "stopped");
        stopped["body"].clone()
    };
    let (_, fault) = adapter.until(|m| m["event"] == "stopped");
    assert_eq!(fault["body"]["text"], "division by zero");
    let log = || std::fs::read_to_string(dir.join("log.txt")).unwrap();
    assert_eq!(log(), "asked\n");

    // To the line that failed, then into the function before it.
    assert_eq!(stop(&mut adapter, "stepBack")["reason"], "step");
    stop(&mut adapter, "stepBack");
    adapter.send("stackTrace", json!({ "threadId": 1 }));
    let (_, trace) = adapter.until(|m| m["command"] == "stackTrace");
    let frames = trace["body"]["stackFrames"].as_array().unwrap();
    let names: Vec<&Value> = frames.iter().map(|f| &f["name"]).collect();
    assert_eq!(names, ["log", "share", "main"]);
    // Before the write, and over it again to the same end.
    while stop(&mut adapter, "stepBack")["text"].is_null() {}
    let again = stop(&mut adapter, "continue");
    assert_eq!(again, fault["body"]);
    assert_eq!(log(), "asked\n");
    let seen = adapter.seen().to_vec();
    assert_eq!(outputs(&seen, "stdout"), ["first\n"]);
    assert_eq!(outputs(&seen, "stderr").len(), 1);
    let calls = outputs(&seen, "console");
    let writes = calls
        .iter()
        .filter(|c| c.starts_with("call commands.append"));
    assert_eq!(writes.count(), 1, "{calls:?}");
    assert!(adapter.disconnect());
}
