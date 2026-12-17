//! Live launches, budgets, validation and gate refusals.

use super::*;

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
            .ends_with("error[RUN008] run.host: host: ../escape.txt is outside the write roots"),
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
    assert_eq!(
        response["message"],
        "launch: error[HST006] host.input-spot: host input enters only a String or Vec<U8> spot"
    );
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
            "the run is not admitted for {}: error[ADM019] \
             admission.incomplete: admission cannot follow every call \
             this code may make",
            fipe_host::display_path(&program)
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
            "the run is not admitted for {}: error[ADM019] \
             admission.incomplete: admission cannot follow every call \
             this code may make",
            fipe_host::display_path(&program)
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
            "the run is not admitted for {}: error[ADM019] \
             admission.incomplete: admission cannot follow every call \
             this code may make",
            fipe_host::display_path(&program)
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
    // The live std host does not offer `extra.ping`.
    let (response, sent) = refused_launch(
        json!({ "program": program, "host": dir.join("host"), "cwd": dir }),
    );
    assert_eq!(response["success"], false);
    assert_eq!(
        response["message"],
        format!(
            "the run is not admitted for {}: error[ADM014] \
             admission.missing-member: the host does not implement \
             required member 121",
            fipe_host::display_path(&program)
        )
    );
    assert!(sent.is_empty(), "{sent:?}");
    // Replay offers every declared member and answers from the trace.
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
            "the run is not admitted for {}: error[ADM015] \
             admission.incompatible-interface: no single host declaration \
             of required member 121 fits",
            fipe_host::display_path(&program)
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
        stopped["body"]["text"]
            .as_str()
            .unwrap()
            .contains("the budget is exhausted"),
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

#[cfg(unix)]
#[test]
fn launch_lines_show_control_characters_without_changing_the_file() {
    let dir = scratch("launch-lines");
    let program = dir.join("café\nπ.fipe");
    let literal = dir.join(r"café\nπ.fipe");
    std::fs::write(&literal, "42\n").unwrap();
    std::fs::write(
        &program,
        "x: Integer = Compile (fault \"left\\nright\")\nx\n",
    )
    .unwrap();
    let (response, events) = refused_launch(json!({"program":program}));
    assert_eq!(response["message"],format!(
        "{} does not check: 1 diagnostic, the first at 1:14: error[CHK009] check.message: the value demanded at compile time Faults: left\\nright",
        fipe_host::display_path(&program)
    ));
    assert!(events.is_empty());
    assert_eq!(
        outputs(&launch(json!({"program":literal})), "stdout"),
        ["42\n"]
    );

    let file = dir.join("café\nπ/child.fipe");
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    std::fs::write(&program, "use self.child\nchild.next 1\n").unwrap();
    std::fs::write(
        &file,
        "\n\npub next: Integer -> Integer = n => (n).div 0\n",
    )
    .unwrap();
    let sent = drive(&[
        json!({"seq":1,"type":"request","command":"launch","arguments":{"program":program}}),
        json!({"seq":2,"type":"request","command":"configurationDone"}),
        json!({"seq":3,"type":"request","command":"stackTrace"}),
    ]);
    let stopped = sent.iter().find(|m| m["event"] == "stopped").unwrap();
    assert_eq!(
        stopped["body"]["description"],
        r"fault in café\nπ.child at 3:37: error[RUN002] run.divide-by-zero: division by zero"
    );
    let source = &sent.last().unwrap()["body"]["stackFrames"][0]["source"];
    assert_eq!(source, &json!({"name":"café\nπ.child","path":file}));
}

#[test]
fn a_fault_keeps_its_short_text_and_the_programs_own_newlines() {
    let program = scratch("fault-text").join("message.fipe");
    for mark in ["\n", "\u{2028}", "\u{2029}"] {
        let spelling = if mark == "\n" { r"\n" } else { mark };
        std::fs::write(&program,format!("\"from\\nprogram\"\nx: Integer = fault \"left{spelling}right\"\nx\n")).unwrap();
        let sent = drive(&[
            json!({"seq":1,"type":"request","command":"launch","arguments":{"program":program}}),
            json!({"seq":2,"type":"request","command":"configurationDone"}),
            json!({"seq":3,"type":"request","command":"exceptionInfo"}),
        ]);
        let text = format!("left{mark}right");
        let line = format!(
            "fault in main at 2:14: error[RUN009] run.message: {}",
            fipe_semantic::decl::visible(&text)
        );
        let stopped =
            &sent.iter().find(|m| m["event"] == "stopped").unwrap()["body"];
        assert_eq!(stopped["description"], line);
        assert_eq!(stopped["text"], text);
        let info = &sent.last().unwrap()["body"];
        assert_eq!(info["description"], line);
        assert_eq!(info["details"]["message"], text);
        assert_eq!(outputs(&sent, "stdout"), ["from\nprogram\n"]);
    }
}
