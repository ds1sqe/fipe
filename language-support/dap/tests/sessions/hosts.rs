//! Host selection, legacy sessions and environment arguments on launch and replay.

use super::*;
use std::path::MAIN_SEPARATOR;

/// The Legacy sessions `fixtures/legacy-sessions.txt` records, as the
/// adapter before host profiles sent them: each `## name` heading and
/// one message per line, `${DIR}` and `${ROOT}` standing for the
/// session's directory and the repository. A session sends the program's
/// path back as it was given, so both are joined from single names.
fn recorded_legacy(dir: &str) -> Vec<(String, Vec<Value>)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/legacy-sessions.txt");
    let encoded = |text: &str| {
        let quoted = serde_json::to_string(text).unwrap();
        quoted[1..quoted.len() - 1].to_string()
    };
    let env = PathBuf::from(dir).join("env.fipe");
    let text = std::fs::read_to_string(path)
        .unwrap()
        .replace(
            "${ROOT}/Documentation/examples/02-outcomes.fipe",
            &encoded(outcomes().to_str().unwrap()),
        )
        .replace("${DIR}/env.fipe", &encoded(&fipe_host::display_path(&env)));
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

/// The example the recorded sessions step through.
fn outcomes() -> PathBuf {
    root()
        .join("Documentation")
        .join("examples")
        .join("02-outcomes.fipe")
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
    let example = outcomes();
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
            "launch: the script's arguments: error[HST017] host.argument-nul: argument 0 contains NUL",
        ),
        (
            json!({ "program": program, "hostProfile": "standard",
                    "host": root.join("tests/fixtures/host") }),
            "launch: error[CLI107] cli.dap.host-sources: host and hostProfile are not accepted together",
        ),
        (
            json!({ "program": program, "hostProfile": "standard",
                    "allowWrite": [dir] }),
            "launch: error[CLI112] cli.dap.allow-write: allowWrite is not accepted with hostProfile standard",
        ),
        (
            json!({ "program": program, "hostProfile": "native" }),
            "launch: error[CLI106] cli.dap.sources: hostProfile is legacy, standard or none, not \"native\"",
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
        "launch: error[CLI113] cli.dap.arguments: script arguments are not accepted with hostProfile none"
    );
}

#[test]
fn each_profile_labels_the_first_check_error() {
    let program = scratch("check-errors").join("many.fipe");
    std::fs::write(&program, "missing == absent\n").unwrap();
    for profile in ["legacy", "standard", "none"] {
        let (response, _) = refused_launch(
            json!({ "program": program, "hostProfile": profile }),
        );
        assert_eq!(
            response["message"],
            format!(
                "{} does not check: 2 diagnostics, the first at 1:1: \
                 error[RES003] resolve.unknown-name: unknown name",
                fipe_host::display_path(&program)
            ),
            "{profile}"
        );
    }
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

#[test]
fn host_errors_count_all_declarations_and_name_the_first_error() {
    let dir = scratch("host-errors");
    let program = dir.join("main.fipe");
    std::fs::write(&program, "1").unwrap();
    let host = dir.join("host");
    std::fs::create_dir(&host).unwrap();
    for (name, label) in
        [("fs", "host module fs"), ("commands", "host commands")]
    {
        let path = host.join(format!("{name}.fipe"));
        std::fs::write(&path, "x = 1\nx = 2\nx = 3").unwrap();
        let (response, _) =
            refused_launch(json!({"program": program, "host": host}));
        assert_eq!(response["message"], format!("{label}: 2 errors, the first at 2:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1"));
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_host_declaration_index_follows_the_sorted_modules() {
    let dir = scratch("host-order");
    let program = dir.join("entry.fipe");
    let host = dir.join("modules");
    std::fs::write(&program, "42\n").unwrap();
    std::fs::create_dir(&host).unwrap();
    for name in ["commands", "fs", "sys", "cli", "text", "config"] {
        let source = if name == "fs" {
            "pub foo: Absent\n"
        } else {
            ""
        };
        std::fs::write(host.join(format!("{name}.fipe")), source).unwrap();
    }
    let (response, events) =
        refused_launch(json!({"program": program, "host": host}));
    assert_eq!(response["message"], format!(
        "{} is refused by the checker: error[ADM028] admission.invalid-declaration: \
         invalid declaration contract reported at module index 4, bytes 9..15", fipe_host::display_path(&program)));
    assert!(events.is_empty());
}

/// A launch of `program` over the host directory `host`, stopped at the
/// fault: the stop's description, and each frame's source and position.
fn stopped_at_fault(
    program: &std::path::Path,
    host: Option<&std::path::Path>,
) -> (String, Vec<String>) {
    let mut arguments = json!({ "program": program });
    arguments["host"] = json!(host);
    if host.is_none() {
        arguments.as_object_mut().unwrap().remove("host");
    }
    let sent = drive(&[
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        json!({ "seq": 2, "type": "request", "command": "launch",
                "arguments": arguments }),
        json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
        json!({ "seq": 4, "type": "request", "command": "stackTrace",
                "arguments": { "threadId": 1 } }),
    ]);
    let launched = sent.iter().find(|m| m["command"] == "launch").unwrap();
    assert_eq!(launched["success"], true, "{launched}");
    let stop = events(&sent)
        .into_iter()
        .find(|e| e["event"] == "stopped")
        .expect("a stop at the fault");
    let description = stop["body"]["description"].as_str().unwrap().to_string();
    let trace = sent.iter().find(|m| m["command"] == "stackTrace").unwrap();
    let frames = trace["body"]["stackFrames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| {
            format!(
                "{} {} {}:{}",
                frame["name"].as_str().unwrap(),
                frame["source"]["path"].as_str().unwrap(),
                frame["line"],
                frame["column"]
            )
        })
        .collect();
    (description, frames)
}

/// The launch of one program beside a host directory whose module is
/// named `module`: the program is `owner.fipe` using the module, or
/// `own.fipe` faulting itself. Both stop with the same description
/// apart from the module's name.
fn host_launches(module: &str) -> [(String, Vec<String>); 2] {
    let dir = scratch(&format!("host-module-{module}"));
    let host = dir.join("host");
    std::fs::create_dir(&host).unwrap();
    std::fs::write(
        host.join(format!("{module}.fipe")),
        "pub boom: Integer -> Integer = n => fault \"in host\"\n",
    )
    .unwrap();
    let owner = dir.join("owner.fipe");
    std::fs::write(&owner, format!("use {module}\n{module}.boom 3\n")).unwrap();
    let own = dir.join("own.fipe");
    std::fs::write(&own, format!("use {module}\nfault \"in entry\"\n"))
        .unwrap();
    [
        stopped_at_fault(&owner, Some(&host)),
        stopped_at_fault(&own, Some(&host)),
    ]
}

/// The end of a frame at `place` of the file that `names` lead to.
fn frame_end(names: &[&str], place: &str) -> String {
    let path: PathBuf = names.iter().collect();
    format!("{MAIN_SEPARATOR}{} {place}", path.display())
}

#[test]
fn a_host_module_named_main_launches_and_faults_in_its_own_text() {
    let main = host_launches("main");
    let other = host_launches("other");
    let renamed = |pair: &(String, Vec<String>)| {
        (
            pair.0.replace("other", "main"),
            pair.1
                .iter()
                .map(|frame| frame.replace("other", "main"))
                .collect::<Vec<_>>(),
        )
    };
    for (main, other) in main.iter().zip(&other) {
        assert_eq!(&renamed(other), main);
    }
    // A fault in the module is in the module's file; the entry's own
    // fault is in the program's file.
    let (description, frames) = &main[0];
    assert_eq!(
        description,
        "fault in main at 1:37: error[RUN009] run.message: in host"
    );
    let end = frame_end(&["host", "main.fipe"], "1:37");
    assert!(frames[0].contains(&end), "{frames:?}");
    let (description, frames) = &main[1];
    assert_eq!(
        description,
        "fault in main at 2:1: error[RUN009] run.message: in entry"
    );
    let end = frame_end(&["own.fipe"], "2:1");
    assert!(frames[0].contains(&end), "{frames:?}");
}

/// As [`host_launches`], the module a file `<module>.fipe` beside the
/// program and no host directory.
fn file_launches(module: &str) -> [(String, Vec<String>); 2] {
    let dir = scratch(&format!("file-module-{module}"));
    std::fs::write(
        dir.join(format!("{module}.fipe")),
        "pub boom: Integer -> Integer = n => fault \"in file\"\n",
    )
    .unwrap();
    let owner = dir.join("owner.fipe");
    std::fs::write(&owner, format!("use {module}\n{module}.boom 3\n")).unwrap();
    let own = dir.join("own.fipe");
    std::fs::write(&own, format!("use {module}\nfault \"in entry\"\n"))
        .unwrap();
    [stopped_at_fault(&owner, None), stopped_at_fault(&own, None)]
}

#[test]
fn a_file_module_named_main_faults_in_its_own_file_and_the_entry_in_its_own() {
    let main = file_launches("main");
    let other = file_launches("other");
    for (main, other) in main.iter().zip(&other) {
        assert_eq!(other.0.replace("other", "main"), main.0);
        let frames: Vec<String> = other
            .1
            .iter()
            .map(|frame| frame.replace("other", "main"))
            .collect();
        assert_eq!(frames, main.1);
    }
    assert_eq!(
        main[0].0,
        "fault in main at 1:37: error[RUN009] run.message: in file"
    );
    let end = frame_end(&["main.fipe"], "1:37");
    assert!(main[0].1[0].contains(&end), "{:?}", main[0].1);
    assert_eq!(
        main[1].0,
        "fault in main at 2:1: error[RUN009] run.message: in entry"
    );
    let end = frame_end(&["own.fipe"], "2:1");
    assert!(main[1].1[0].contains(&end), "{:?}", main[1].1);
}
