//! Host selection, legacy sessions and environment arguments on launch and replay.

use super::*;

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
    let path = PathBuf::from(dir).join("env.fipe");
    let encoded =
        serde_json::to_string(&fipe_host::display_path(&path)).unwrap();
    let text = text.replace("${DIR}/env.fipe", &encoded[1..encoded.len() - 1]);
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

#[test]
fn a_host_module_named_main_is_refused_before_launch() {
    let dir = scratch("host-main");
    let program = dir.join("owner.fipe");
    let host = dir.join("host");
    std::fs::create_dir(&host).unwrap();
    std::fs::write(&program, "use main as h\nh.boom 3\n").unwrap();
    std::fs::write(
        host.join("main.fipe"),
        "pub boom: Integer -> Integer = n => fault \"in host\"\n",
    )
    .unwrap();
    let (response, events) =
        refused_launch(json!({ "program": program, "host": host }));
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        "launch: error[HST004] host.main: host file main.fipe conflicts with the program entry"
    );
    assert!(events.is_empty(), "{events:?}");
}
