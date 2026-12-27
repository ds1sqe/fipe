//! Going back over lines that ran, and on again.

use super::*;

/// The text of the stop at the first line of the program.
const FIRST: &str = "no line ran before this one";

/// Run `test` with a checkpoint at every line, at every seventh and only at
/// the first: a client cannot tell them apart.
fn wherever_checkpoints_are(test: impl Fn(usize)) {
    for each in [1, 7, usize::MAX] {
        test(each);
    }
}

/// A program that calls no host, launched.
fn start(name: &str, program: &str, each: usize) -> (Client, PathBuf) {
    let (mut client, path) =
        scratch(&format!("{name}-{each}"), program, "value ()\n");
    client.session.checkpoint_each(each);
    (client, path)
}

/// What the client sees at a stop: each frame, and the variables of each of
/// its scopes. The charge is among them, so no two stops look the same.
fn seen(client: &mut Client) -> Vec<Value> {
    let response = client.request("stackTrace", json!({ "threadId": 1 }));
    let frames = response["body"]["stackFrames"].as_array().unwrap();
    frames
        .iter()
        .map(|frame| {
            let scopes = client
                .request("scopes", json!({ "frameId": frame["id"] }))["body"]
                ["scopes"]
                .take();
            let shown: Vec<Value> = scopes
                .as_array()
                .unwrap()
                .iter()
                .map(|scope| {
                    let reference = scope["variablesReference"].as_u64();
                    let variables: Vec<Value> = client
                        .variables(reference.unwrap())
                        .into_iter()
                        .map(|(name, value, _)| json!([name, value]))
                        .collect();
                    json!([scope["name"], variables])
                })
                .collect();
            json!([frame, shown])
        })
        .collect()
}

fn go(client: &mut Client, command: &str) {
    let response = client.request(command, json!({ "threadId": 1 }));
    assert_eq!(response["success"], true, "{command}: {response}");
}

/// Go back one line, or to a breakpoint; the reason and text of the stop.
fn back(client: &mut Client, command: &str) -> (String, Option<String>) {
    go(client, command);
    let stopped = client.sent.last().unwrap();
    assert_eq!(stopped["event"], "stopped", "{stopped}");
    let text = |field: &str| stopped["body"][field].as_str().map(String::from);
    (text("reason").unwrap(), text("text"))
}

fn over(client: &Client) -> bool {
    client.sent.last().unwrap()["event"] == "terminated"
}

fn output(client: &Client, category: &str) -> Vec<String> {
    client
        .sent
        .iter()
        .filter(|m| m["body"]["category"] == category)
        .map(|m| m["body"]["output"].as_str().unwrap().to_string())
        .collect()
}

fn names(client: &mut Client) -> Vec<(String, u64)> {
    seen(client)
        .iter()
        .map(|frame| {
            let name = frame[0]["name"].as_str().unwrap().to_string();
            (name, frame[0]["line"].as_u64().unwrap())
        })
        .collect()
}

fn local(client: &mut Client, frame: u64, name: &str) -> String {
    let locals = client.scope(frame, "Locals");
    let found = locals.into_iter().rfind(|(bound, _, _)| bound == name);
    found.unwrap_or_else(|| panic!("no local {name}")).1
}

fn breakpoints(client: &mut Client, path: &PathBuf, breakpoints: &Value) {
    let response = client.request(
        "setBreakpoints",
        json!({ "source": { "path": path }, "breakpoints": breakpoints }),
    );
    let set = response["body"]["breakpoints"].as_array().unwrap();
    assert!(set.iter().all(|set| set["verified"] == true), "{set:?}");
}

/// Launch an example under its trace, with a breakpoint on each line:
/// `stepIn` alone goes past a call that takes the place of its caller on
/// one line.
fn launched(name: &str, each: usize) -> Client {
    let mut client = Client::new();
    let path = example(name);
    client.launch(json!({
        "program": path,
        "host": root().join("tests/fixtures/host"),
        "trace": root().join(format!("tests/fixtures/traces/{name}.txt")),
        "stopOnEntry": true,
        "budget": 1_000_000,
    }));
    client.session.checkpoint_each(each);
    let lines = std::fs::read_to_string(&path).unwrap().lines().count();
    let every: Vec<Value> =
        (1..=lines).map(|line| json!({ "line": line })).collect();
    client.request(
        "setBreakpoints",
        json!({ "source": { "path": path }, "breakpoints": every }),
    );
    client.request("configurationDone", json!({}));
    client
}

#[test]
fn each_example_goes_back_to_its_start_and_gives_the_same_run_again() {
    for name in [
        "01-files",
        "02-outcomes",
        "03-types",
        "04-text",
        "05-modules",
        "geometry",
    ] {
        let mut client = launched(name, 1);
        let mut stops = Vec::new();
        while !over(&client) {
            stops.push(seen(&mut client));
            go(&mut client, "stepIn");
        }
        let ways =
            [1, 7, usize::MAX].map(|each| there_and_back(name, &stops, each));
        assert!(ways[0] == ways[1] && ways[0] == ways[2], "{name}");
    }
}

/// Go to the last of `stops`, back to the first and on to the end; what the
/// client sees at each line on the way back.
fn there_and_back(
    name: &str,
    stops: &[Vec<Value>],
    each: usize,
) -> Vec<Vec<Value>> {
    // The end is no stop to go back from: stand at the last one.
    let mut client = launched(name, each);
    for _ in 1..stops.len() {
        go(&mut client, "stepIn");
    }
    let mut way = Vec::new();
    let mut at = stops.len() - 1;
    loop {
        let (_, text) = back(&mut client, "stepBack");
        let here = seen(&mut client);
        // `stepIn` does not stop at each line of the prelude.
        match stops[..at.max(1)].iter().rposition(|stop| *stop == here) {
            Some(earlier) => at = earlier,
            None => assert_eq!(
                here[0][0]["source"]["name"], "prelude",
                "{name}: {at}: {here:#?}"
            ),
        }
        way.push(here);
        if let Some(text) = text {
            assert_eq!((at, text.as_str()), (0, FIRST), "{name}");
            break;
        }
    }
    for stop in stops {
        assert_eq!(seen(&mut client), *stop, "{name}");
        go(&mut client, "stepIn");
    }
    assert!(over(&client), "{name}");
    let expected = common::expected(name);
    assert_eq!(output(&client, "console"), expected.console, "{name}");
    assert_eq!(output(&client, "stdout").concat(), expected.success);
    assert_eq!(output(&client, "stderr").concat(), expected.error);
    way
}

#[test]
fn from_a_fault_the_line_that_failed_has_its_frames_and_variables() {
    let program = "\
half = n => {
    m = n - 2
    n.div m
}
outer = a => {
    b = a * 2
    (half b) + 1
}
top = x => {
    y = x + 1
    (outer y) + y
}
(top 0) + 1
";
    wherever_checkpoints_are(|each| {
        let (mut client, _) = start("back-fault", program, each);
        client.request("configurationDone", json!({}));
        let fault = client.last("stopped");
        assert_eq!(fault["reason"], "exception");
        let sent = output(&client, "stderr");
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(names(&mut client), [("fault".into(), 3)]);
        assert_eq!(back(&mut client, "stepBack"), ("step".into(), None));
        let frames = [("half", 3), ("outer", 7), ("top", 11), ("main", 13)]
            .map(|(name, line)| (name.to_string(), line));
        assert_eq!(names(&mut client), frames);
        for (frame, name, value) in [
            (0, "n", "2"),
            (0, "m", "0"),
            (1, "a", "1"),
            (1, "b", "2"),
            (2, "x", "0"),
            (2, "y", "1"),
        ] {
            assert_eq!(local(&mut client, frame, name), value, "{name}");
        }
        let refused = client.request("exceptionInfo", json!({ "threadId": 1 }));
        assert_eq!(refused["success"], false, "the run is before its Fault");
        back(&mut client, "stepBack");
        assert_eq!(client.top()["line"], 2);
        // On again: the same Fault, and its description is sent once.
        go(&mut client, "continue");
        assert_eq!(client.last("stopped"), fault);
        assert_eq!(output(&client, "stderr"), sent);
        assert_eq!(output(&client, "console"), sent);
        go(&mut client, "continue");
        assert!(over(&client));
    });
}

#[test]
fn a_line_that_fails_after_a_call_returned_is_the_one_gone_back_to() {
    let program = "f = n => {\n    k = n - 1\n    k\n}\n(10).div (f 1)\n";
    wherever_checkpoints_are(|each| {
        let (mut client, _) = start("back-return", program, each);
        client.request("configurationDone", json!({}));
        back(&mut client, "stepBack");
        assert_eq!(names(&mut client), [("main".into(), 5)]);
        // From the line after a call, the last line that ran is in the function.
        go(&mut client, "stepIn");
        go(&mut client, "stepOut");
        assert_eq!(names(&mut client), [("main".into(), 5)]);
        back(&mut client, "stepBack");
        assert_eq!(client.top()["name"], "f");
    });
}

#[test]
fn a_fault_after_a_recursive_call_goes_back_to_the_frame_that_failed() {
    let program = "f = n => if n == 0 { 1 } else { n.div ((f (n - 1)) - 1) }\n\
                   f 1\n";
    wherever_checkpoints_are(|each| {
        let (mut client, _) = start("back-recursion", program, each);
        client.request("configurationDone", json!({}));
        back(&mut client, "stepBack");
        assert_eq!(names(&mut client), [("f".into(), 1), ("main".into(), 2)]);
        assert_eq!(local(&mut client, 0, "n"), "1");
    });
}

#[test]
fn reverse_continue_stops_at_the_last_breakpoint_or_the_first_line() {
    let program = "\
f = n => {
    k = n + 1
    k * 2
}
a = f 1
b = Just a |: f |: f
c = f 3
\"end\"
";
    wherever_checkpoints_are(|each| {
        let (mut client, path) = start("reverse", program, each);
        let lines =
            json!([{ "line": 2 }, { "line": 6, "column": 17 }, { "line": 8 }]);
        breakpoints(&mut client, &path, &lines);
        client.request("configurationDone", json!({}));
        while client.top()["line"] != 8 {
            go(&mut client, "continue");
        }
        // The stage breakpoint stops where its line starts.
        let mut stops = Vec::new();
        loop {
            let (reason, text) = back(&mut client, "reverseContinue");
            let hits = client.last("stopped")["hitBreakpointIds"].clone();
            let line = client.top()["line"].as_u64().unwrap();
            stops.push((line, reason, hits));
            if let Some(text) = text {
                assert_eq!(text, FIRST);
                break;
            }
        }
        let hit = |line, id| (line, String::from("breakpoint"), json!([id]));
        let start = (5, String::from("step"), Value::Null);
        let all =
            [hit(2, 1), hit(2, 1), hit(2, 1), hit(6, 2), hit(2, 1), start];
        assert_eq!(stops, all);
        // At the first line it stays there and says so again.
        let (_, text) = back(&mut client, "stepBack");
        assert_eq!(
            (client.top()["line"].as_u64(), text),
            (Some(5), Some(FIRST.into()))
        );
        // Breakpoints set now work from here.
        breakpoints(&mut client, &path, &json!([{ "line": 7 }]));
        go(&mut client, "continue");
        assert_eq!(client.last("stopped")["reason"], "breakpoint");
        assert_eq!(client.top()["line"], 7);
        go(&mut client, "continue");
        assert!(over(&client));
        assert_eq!(output(&client, "stdout"), ["\"end\"\n"]);
    });
}

#[test]
fn a_stop_before_any_line_and_a_program_that_does_not_stop_are_refused() {
    let (mut client, _) = scratch("back-refused", "1 + 1\n", "value ()\n");
    let refused = |client: &mut Client| {
        for command in ["stepBack", "reverseContinue"] {
            let response = client.send(command, json!({ "threadId": 1 }));
            assert_eq!(
                response["message"],
                "error[CLI093] cli.dap.not-stopped: the program is not \
                 stopped at a line"
            );
        }
    };
    refused(&mut client);
    client.send("configurationDone", json!({}));
    refused(&mut client);
    client.send("pause", json!({ "threadId": 1 }));
    client.session.advance(1);
    client.sent.extend(client.session.out.take());
    assert_eq!(client.last("stopped")["reason"], "pause");
    refused(&mut client);
    go(&mut client, "continue");
    assert!(over(&client));
    refused(&mut client);
}

/// Calls that take each other's place: 1,501 lines in one frame.
const LONG: &str = "spin = n => if n == 0 { 0 } else { spin (n - 1) }\n\
                    spin 1500\n\"end\"\n";

#[test]
fn a_long_run_goes_back_to_any_of_its_lines() {
    wherever_checkpoints_are(|each| {
        let (mut client, path) = start("back-long", LONG, each);
        breakpoints(&mut client, &path, &json!([{ "line": 3 }]));
        client.request("configurationDone", json!({}));
        for n in ["0", "1", "2"] {
            back(&mut client, "stepBack");
            assert_eq!(local(&mut client, 0, "n"), n);
        }
        go(&mut client, "continue");
        assert_eq!(client.top()["line"], 3);
        let (_, text) = back(&mut client, "reverseContinue");
        assert_eq!(text.as_deref(), Some(FIRST));
        assert_eq!(names(&mut client), [("main".into(), 2)]);
        // On the way there is a breakpoint now, and it is the last one.
        go(&mut client, "continue");
        let both = json!([{ "line": 1 }, { "line": 3 }]);
        breakpoints(&mut client, &path, &both);
        let (reason, _) = back(&mut client, "reverseContinue");
        assert_eq!(reason, "breakpoint");
        assert_eq!(local(&mut client, 0, "n"), "0");
        breakpoints(&mut client, &path, &json!([]));
        go(&mut client, "continue");
        assert!(over(&client));
        assert_eq!(output(&client, "stdout"), ["0\n", "\"end\"\n"]);
    });
}

#[test]
fn a_run_on_its_way_back_says_nothing_and_takes_a_pause_and_an_end() {
    let on_its_way = |command| {
        let (mut client, path) = start("back-way", LONG, usize::MAX);
        let lines = json!([{ "line": 1 }, { "line": 3 }]);
        breakpoints(&mut client, &path, &lines);
        client.request("configurationDone", json!({}));
        while client.top()["line"] != 3 {
            go(&mut client, "continue");
        }
        client.send(command, json!({ "threadId": 1 }));
        client.session.advance(1_000);
        assert!(client.session.running());
        assert_eq!(client.session.out.take(), Vec::<Value>::new());
        client
    };
    for command in ["stepBack", "reverseContinue"] {
        let mut client = on_its_way(command);
        client.request("pause", json!({ "threadId": 1 }));
        let stopped = client.last("stopped");
        assert_eq!(stopped["reason"], "pause");
        assert_eq!(client.top()["name"], "spin");
        let n: u64 = local(&mut client, 0, "n").parse().unwrap();
        assert!((1..1_500).contains(&n), "{n}");
        // An ordinary stop: the run goes on from it as any other.
        go(&mut client, "continue");
        assert_eq!(client.last("stopped")["reason"], "breakpoint");
        assert_eq!(local(&mut client, 0, "n"), (n - 1).to_string());

        let mut client = on_its_way(command);
        client.request("terminate", json!({}));
        assert!(over(&client));
        assert_eq!(output(&client, "stdout"), ["0\n"]);
    }
}

#[test]
fn a_pause_on_the_way_back_never_shows_a_frame_at_a_line_of_another() {
    let (mut client, path) = pause::two_files("back-frames");
    client.session.checkpoint_each(usize::MAX);
    breakpoints(&mut client, &path, &json!([{ "line": 5 }]));
    client.request("configurationDone", json!({}));
    let mut tops = Vec::new();
    for stops in 1.. {
        assert_eq!(client.top()["line"], 5);
        client.send("stepBack", json!({ "threadId": 1 }));
        client.session.advance(stops);
        if !client.session.running() {
            break;
        }
        client.send("pause", json!({ "threadId": 1 }));
        client.session.advance(1);
        // Line 3 is the first after both files have their values.
        if !tops.is_empty() || client.top()["line"] == 3 {
            tops.push(pause::top_of_its_own(&mut client));
        }
        if tops.last().is_some_and(|top| top.0 == "main" && top.1 == 4)
            && tops.iter().any(|top| top.0 == "twice")
        {
            // Back from there it is the last line of the function that is gone.
            back(&mut client, "stepBack");
            let top = pause::top_of_its_own(&mut client);
            assert_eq!(top, ("twice".into(), 4, None));
        }
        go(&mut client, "continue");
    }
    assert_eq!(pause::are_the_first(tops), 6);
}
