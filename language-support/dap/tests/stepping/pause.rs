//! What a paused program shows.

use super::*;

#[test]
fn a_pause_shows_the_line_the_run_is_at() {
    let program = "f = n => {\n    a = n + 1\n    a * 2\n}\nb = f 1\nb\n";
    let (mut client, path) = scratch("pause-line", program, "value ()\n");
    client.request(
        "setBreakpoints",
        json!({ "source": { "path": path }, "breakpoints": [{ "line": 5 }] }),
    );
    client.request("configurationDone", json!({}));
    assert_eq!(client.top()["line"], 5);
    client.send("continue", json!({ "threadId": 1 }));
    // Enough to be in `f`, and not at its end.
    client.session.advance(4);
    client.send("pause", json!({ "threadId": 1 }));
    client.session.advance(1);
    let top = client.top();
    assert_eq!((&top["name"], &top["line"]), (&json!("f"), &json!(2)));
}

/// `main` gives a value to a function in a file of its own. Its last
/// expression, `a * 2`, runs when its frame is gone and that of `main` is the
/// one the client sees.
pub fn two_files(name: &str) -> (Client, PathBuf) {
    let dir = std::env::temp_dir()
        .join(format!("fipe-dap-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.fipe");
    let main = "use leaf\nanswer: Integer = 24\nb = 5\n    | leaf.twice\nb\n";
    std::fs::write(&path, main).unwrap();
    let leaf = "pub answer: Integer = 9\n\
                pub twice = n => {\n    a = n + 1\n    a * 2\n}\n";
    std::fs::write(dir.join("leaf.fipe"), leaf).unwrap();
    let mut client = Client::new();
    client.launch(json!({ "program": path, "cwd": dir }));
    (client, path)
}

/// The top frame at a stop: its name, its line and `out`.
type Top = (String, u64, Option<String>);

/// The top frames of `two_files` from line 3 on.
const TOPS: [(&str, u64, Option<&str>); 7] = [
    ("main", 3, None),
    ("main", 4, Some("not yet")),
    ("twice", 3, None),
    ("twice", 4, None),
    // `twice` is gone, its last expression still runs.
    ("main", 4, Some("not yet")),
    ("main", 3, None),
    ("main", 5, None),
];

/// `tops`, seen at one stop after another, are the first of `TOPS`; how many.
pub fn are_the_first(mut tops: Vec<Top>) -> usize {
    tops.dedup();
    let tops: Vec<_> = tops
        .iter()
        .map(|(name, line, out)| (name.as_str(), *line, out.as_deref()))
        .collect();
    assert_eq!(tops, TOPS[..tops.len()]);
    tops.len()
}

/// The name and line of the top frame, and the `out` of its Pipe scope. Its
/// file and the value it gives a name are those of its own module.
pub fn top_of_its_own(client: &mut Client) -> Top {
    let top = client.top();
    let name = top["name"].as_str().unwrap().to_string();
    let (file, answer) = if name == "twice" {
        ("leaf.fipe", "9")
    } else {
        ("main.fipe", "24")
    };
    let path = top["source"]["path"].as_str().unwrap();
    assert!(path.ends_with(file), "{top}");
    let value = client
        .request("evaluate", json!({ "expression": "answer", "frameId": 0 }));
    assert_eq!(value["body"]["result"], answer, "{top}");
    let scopes = client.request("scopes", json!({ "frameId": 0 }));
    let scopes = scopes["body"]["scopes"].as_array().unwrap();
    let out = scopes.iter().any(|scope| scope["name"] == "Pipe").then(|| {
        let pipe = client.pipe();
        pipe.into_iter().find(|(name, _)| name == "out").unwrap().1
    });
    (name, top["line"].as_u64().unwrap(), out)
}

#[test]
fn a_pause_never_shows_a_frame_at_a_line_of_another() {
    let (mut client, path) = two_files("pause-frames");
    let breakpoints = |client: &mut Client, lines: Value| {
        client.request(
            "setBreakpoints",
            json!({ "source": { "path": path }, "breakpoints": lines }),
        );
    };
    breakpoints(&mut client, json!([{ "line": 3 }]));
    client.request("configurationDone", json!({}));
    breakpoints(&mut client, json!([]));
    // A pause at each stop of the machine.
    let mut tops = vec![top_of_its_own(&mut client)];
    loop {
        client.send("continue", json!({ "threadId": 1 }));
        client.session.advance(1);
        if !client.session.running() {
            break;
        }
        client.send("pause", json!({ "threadId": 1 }));
        client.session.advance(1);
        tops.push(top_of_its_own(&mut client));
    }
    assert_eq!(are_the_first(tops), TOPS.len());
}

#[test]
fn a_fault_shows_the_pipe_it_happened_in_and_no_other() {
    let fails = "f = n => {\n    a = n\n    (1).div a\n}\n";
    for (name, program, line, mark) in [
        (
            "stage",
            "xs: Vec<Integer> = []\nxs\n    | head\n".into(),
            3,
            true,
        ),
        ("called", format!("{fails}[2, 0]\n    | map f\n"), 3, false),
        ("after", format!("{fails}b = 1 | f\nf (b - 1)\n"), 3, false),
    ] {
        let name = format!("fault-pipe-{name}");
        let (mut client, _) = scratch(&name, &program, "value ()\n");
        client.request("configurationDone", json!({}));
        assert_eq!(client.last("stopped")["reason"], "exception", "{name}");
        assert_eq!(client.top()["line"], line, "{name}");
        let scopes = client.request("scopes", json!({ "frameId": 0 }));
        let scopes = scopes["body"]["scopes"].as_array().unwrap().clone();
        let shown = scopes.iter().any(|scope| scope["name"] == "Pipe");
        assert_eq!(shown, mark, "{name}: {scopes:?}");
    }
}
