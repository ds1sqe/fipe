//! Import discovery and source names in compile diagnostics.

use super::*;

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

fn file_fault(name: &str) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("fault-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{name}.fipe"));
    let program = dir.join("owner.fipe");
    std::fs::write(
        &file,
        "\n\n\n\n\npub boom: Integer -> Integer = n => fault \"bad\"\n",
    )
    .unwrap();
    std::fs::write(&program, format!("use {name} as m\nm.boom 3")).unwrap();
    for profile in ["legacy", "standard", "none"] {
        let sent = drive(&[
            json!({ "seq": 1, "type": "request", "command": "initialize" }),
            json!({ "seq": 2, "type": "request", "command": "launch",
                "arguments": { "program": program, "hostProfile": profile } }),
            json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
            json!({ "seq": 4, "type": "request", "command": "stackTrace",
                "arguments": { "threadId": 1 } }),
        ]);
        let stopped = sent.iter().find(|m| m["event"] == "stopped").unwrap();
        assert_eq!(
            stopped["body"]["description"],
            format!("fault in {name} at 6:37: error[RUN009] run.message: bad"),
            "{profile}"
        );
        let stack = sent.iter().find(|m| m["command"] == "stackTrace").unwrap();
        let frame = &stack["body"]["stackFrames"][0];
        assert_eq!(frame["source"]["name"], name);
        assert_eq!(frame["source"]["path"], json!(file));
        assert_eq!(frame["line"], 6);
        assert_eq!(frame["column"], 37);
    }
}

#[test]
fn file_fault_in_main() {
    file_fault("main");
}

#[test]
fn file_fault_in_commands() {
    file_fault("commands");
}

#[test]
fn file_fault_in_prelude() {
    file_fault("prelude");
}

#[test]
fn programs_without_nodes_return_unit_without_an_entry_stop() {
    let dir = scratch("no-nodes");
    let program = dir.join("entry.fipe");
    std::fs::write(dir.join("leaf.fipe"), "pub type Leaf { pub n: Integer }")
        .unwrap();
    for text in [
        "",
        " \t\n",
        "# A note.\n",
        "## A note.\n",
        "pub type Leaf { pub n: Integer }",
        "use leaf as m",
    ] {
        std::fs::write(&program, text).unwrap();
        for entry in [false, true] {
            let sent =
                launch(json!({ "program": program, "stopOnEntry": entry }));
            assert_eq!(sent[3]["command"], "configurationDone");
            assert_eq!(sent[3]["success"], true);
            assert_eq!(outputs(&sent, "console"), ["value ()\n"]);
            assert_eq!(sent[5]["event"], "exited");
            assert_eq!(sent[5]["body"]["exitCode"], 0);
            assert_eq!(sent[6]["event"], "terminated");
            assert_eq!(sent.len(), 7);
        }
    }
}

#[test]
fn a_module_initializer_is_an_entry_stop_even_without_an_entry_line() {
    let dir = scratch("initializer");
    let program = dir.join("entry.fipe");
    for name in ["value", "prelude"] {
        let file = dir.join(format!("{name}.fipe"));
        std::fs::write(&program, format!("use {name}")).unwrap();
        std::fs::write(&file, "pub n = 1").unwrap();
        let sent = drive(&[
            json!({"seq":1, "type":"request", "command":"launch",
                "arguments":{"program":program, "stopOnEntry":true}}),
            json!({"seq":2, "type":"request", "command":"configurationDone"}),
            json!({"seq":3, "type":"request", "command":"stackTrace"}),
            json!({"seq":4, "type":"request", "command":"continue"}),
        ]);
        assert_eq!(sent[3]["body"]["reason"], "entry");
        let frame = &sent[4]["body"]["stackFrames"][0];
        assert_eq!(frame["source"], json!({"path":file,"name":name}));
        assert_eq!(
            (frame["line"].as_u64(), frame["column"].as_u64()),
            (Some(1), Some(5))
        );
        assert_eq!(outputs(&sent, "console"), ["value ()\n"]);
        assert_eq!(sent.last().unwrap()["event"], "terminated");
    }
}

#[test]
fn source_references_follow_the_current_launch_and_the_actual_prelude() {
    let dir = scratch("recorded-source");
    let program = dir.join("owner.fipe");
    let file = dir.join("prelude.fipe");
    std::fs::write(&file, "pub k: Integer = 2\n").unwrap();
    std::fs::write(&program, "use prelude as p\n[3, 1, 2] | sort\n").unwrap();
    let mut session = Session::default();
    let mut seq = 0;
    let mut request = |command: &str, arguments: Value, success: bool| {
        seq += 1;
        session.handle(&json!({"type":"request","seq":seq,"command":command,"arguments":arguments}));
        session.settle();
        let sent = session.out.take();
        let response = &sent[0];
        assert_eq!(response["request_seq"], seq);
        assert_eq!(response["command"], command);
        assert_eq!(response["success"], success, "{response}");
        response["body"].clone()
    };
    request("source", json!({"sourceReference":1}), false);
    let mut earlier = Vec::new();
    for profile in ["legacy", "standard", "none"] {
        request(
            "launch",
            json!({"program":program,"hostProfile":profile,"budget":8}),
            true,
        );
        request("configurationDone", json!({}), true);
        let stack = request("stackTrace", json!({}), true);
        let frame = &stack["stackFrames"][0];
        assert_eq!(frame["line"], 309);
        assert_eq!(frame["column"], 46);
        let source = &frame["source"];
        assert_eq!(source["name"], "prelude");
        assert!(source.get("path").is_none());
        let id = source["sourceReference"].as_i64().unwrap();
        assert!((1..=i64::from(i32::MAX)).contains(&id));
        assert!(!earlier.contains(&id));
        let expected = fipe_semantic::decl::prelude_source();
        let args = json!({"sourceReference":id,"source":source});
        assert_eq!(request("source", args.clone(), true)["content"], expected);
        assert_eq!(request("stackTrace", json!({}), true), stack);
        request("launch", json!({"program":dir.join("missing.fipe")}), false);
        assert_eq!(request("source", args, true)["content"], expected);
        for absent in [
            json!(0),
            json!(-1),
            json!("1"),
            json!(null),
            json!(2_147_483_648_u64),
        ] {
            request("source", json!({"sourceReference":absent}), false);
        }
        earlier.push(id);
        request(
            "launch",
            json!({"program":program,"stopOnEntry":true}),
            true,
        );
        request("configurationDone", json!({}), true);
        let stack = request("stackTrace", json!({}), true);
        assert_eq!(
            stack["stackFrames"][0]["source"],
            json!({"name":"prelude","path":file})
        );
        for old in &earlier {
            request("source", json!({"sourceReference":old}), false);
        }
        request(
            "source",
            json!({"source":{"path":file},"sourceReference":0}),
            false,
        );
    }
}

#[test]
fn an_ordinary_library_frame_and_a_prelude_fault_have_different_references() {
    use fipe_host::SourceProfile;
    use fipe_host_runner::PrepareProfile;

    let dir = scratch("library-frame");
    let library = dir.join("library.fipe");
    let sort = dir.join("sort.fipe");
    std::fs::write(&library, "use std.path\npath.parse \"a/b\"\n").unwrap();
    std::fs::write(&sort, "[3, 1, 2] | sort\n").unwrap();
    let sent = drive(&[
        json!({"seq":1, "type":"request", "command":"launch",
            "arguments":{"program":library,"hostProfile":"standard","stopOnEntry":true}}),
        json!({"seq":2, "type":"request", "command":"configurationDone"}),
        json!({"seq":3, "type":"request", "command":"stackTrace"}),
        json!({"seq":4, "type":"request", "command":"source",
            "arguments":{"sourceReference":1}}),
        json!({"seq":5, "type":"request", "command":"launch",
            "arguments":{"program":sort,"budget":6}}),
        json!({"seq":6, "type":"request", "command":"configurationDone"}),
        json!({"seq":7, "type":"request", "command":"stackTrace"}),
        json!({"seq":8, "type":"request", "command":"source",
            "arguments":{"sourceReference":1}}),
        json!({"seq":9, "type":"request", "command":"source",
            "arguments":{"sourceReference":2}}),
    ]);
    let response = |seq| sent.iter().find(|m| m["request_seq"] == seq).unwrap();
    let frame = &response(3)["body"]["stackFrames"][0];
    assert_eq!(
        frame["source"],
        json!({"name":"std.path","sourceReference":1})
    );
    let prepared = SourceProfile::Standard.prepared().unwrap();
    let (_, text) = prepared
        .sources()
        .find(|(name, _)| *name == "std.path")
        .unwrap();
    assert_eq!(response(4)["body"]["content"], text);
    assert_eq!(
        response(7)["body"]["stackFrames"][0]["source"],
        json!({"name":"prelude","sourceReference":2})
    );
    assert_eq!(response(8)["success"], false);
    assert_eq!(
        response(8)["message"],
        "error[CLI100] cli.dap.source: no text for sourceReference 1"
    );
    assert_eq!(
        response(9)["body"]["content"],
        fipe_semantic::decl::prelude_source()
    );
}

#[test]
fn a_pipe_in_a_file_and_the_entry_keep_separate_breakpoints() {
    let dir = scratch("file-marks");
    let program = dir.join("owner.fipe");
    for name in ["main", "prelude", "commands"] {
        let file = dir.join(format!("{name}.fipe"));
        std::fs::write(&program, format!("use {name} as data\ndata.xs\n"))
            .unwrap();
        std::fs::write(
            &file,
            "# A note.\n\npub xs = [3, 1, 2]\npub ys = xs | sort\n",
        )
        .unwrap();
        for clear in [false, true] {
            let mut requests = vec![
                json!({"seq":1, "type":"request", "command":"initialize",
                    "arguments":{"linesStartAt1":false,"columnsStartAt1":false}}),
                json!({"seq":2, "type":"request", "command":"launch","arguments":{"program":program}}),
                json!({"seq":3, "type":"request", "command":"breakpointLocations",
                    "arguments":{"source":{"path":file},"line":3}}),
                json!({"seq":4, "type":"request", "command":"setBreakpoints",
                    "arguments":{"source":{"path":file},"breakpoints":[{"line":3,"column":12}]}}),
                json!({"seq":5, "type":"request", "command":"setBreakpoints",
                    "arguments":{"source":{"path":program},"breakpoints":[{"line":1}]}}),
            ];
            if clear {
                requests.push(json!({"seq":6, "type":"request", "command":"setBreakpoints",
                    "arguments":{"source":{"path":file},"breakpoints":[]}}));
            }
            requests.extend([
                json!({"seq":7, "type":"request", "command":"configurationDone"}),
                json!({"seq":8, "type":"request", "command":"stackTrace"}),
                json!({"seq":9, "type":"request", "command":"continue"}),
            ]);
            if !clear {
                requests.push(
                    json!({"seq":10, "type":"request", "command":"stackTrace"}),
                );
                requests.push(
                    json!({"seq":11, "type":"request", "command":"continue"}),
                );
            }
            let sent = drive(&requests);
            let response = |seq| {
                &sent.iter().find(|m| m["request_seq"] == seq).unwrap()["body"]
            };
            assert_eq!(
                response(3)["breakpoints"],
                json!([{"line":3,"column":12}])
            );
            assert_eq!(
                response(4)["breakpoints"],
                json!([{"id":1,"verified":true,"line":3,"column":12}])
            );
            if !clear {
                let stage = &response(8)["stackFrames"][0];
                assert_eq!(stage["source"]["path"], json!(file));
                assert_eq!(stage["name"], format!("{name} (init)"));
                assert_eq!(stage["line"], 3);
                assert_eq!(stage["column"], 14);
            }
            let entry = &response(if clear { 8 } else { 10 })["stackFrames"][0];
            assert_eq!(entry["source"]["path"], json!(program));
            assert_eq!(entry["line"], 1);
            assert_eq!(entry["column"], 0);
            let hits: Vec<_> = sent
                .iter()
                .filter(|m| m["event"] == "stopped")
                .map(|m| m["body"]["hitBreakpointIds"].clone())
                .collect();
            assert_eq!(
                json!(hits),
                if clear {
                    json!([[2]])
                } else {
                    json!([[1], [2]])
                }
            );
            assert_eq!(sent.last().unwrap()["event"], "terminated");
        }
    }
}

#[test]
fn a_file_with_a_shared_name_supplies_the_local_names() {
    let dir = scratch("locals-file");
    let program = dir.join("owner.fipe");
    for name in ["main", "prelude", "commands"] {
        let file = dir.join(format!("{name}.fipe"));
        std::fs::write(
            &program,
            format!("use {name} as data\ndata.twice data.n\n"),
        )
        .unwrap();
        std::fs::write(&file,"# A note.\n\npub n = 4\npub twice: Integer -> Integer = starting => {\n    added = starting + 1\n    added * 2\n}\n").unwrap();
        let sent = drive(&[
            json!({"seq":1,"type":"request","command":"launch","arguments":{"program":program}}),
            json!({"seq":2,"type":"request","command":"setBreakpoints",
                "arguments":{"source":{"path":file},"breakpoints":[{"line":6}]}}),
            json!({"seq":3,"type":"request","command":"configurationDone"}),
            json!({"seq":4,"type":"request","command":"stackTrace"}),
            json!({"seq":5,"type":"request","command":"evaluate","arguments":{"expression":"starting"}}),
            json!({"seq":6,"type":"request","command":"evaluate","arguments":{"expression":"added"}}),
            json!({"seq":7,"type":"request","command":"evaluate","arguments":{"expression":"n"}}),
        ]);
        let response = |seq| {
            &sent.iter().find(|m| m["request_seq"] == seq).unwrap()["body"]
        };
        let top = &response(4)["stackFrames"][0];
        assert_eq!(top["source"]["path"], json!(file));
        assert_eq!(top["line"], 6);
        assert_eq!(response(5)["result"], "4");
        assert_eq!(response(6)["result"], "5");
        assert_eq!(response(7)["result"], "4");
    }
}

#[test]
fn an_empty_body_has_no_frame_between_machine_stops() {
    let program = scratch("empty-frame").join("empty.fipe");
    std::fs::write(&program, "").unwrap();
    let mut session = Session::default();
    session.handle(&json!({"type":"request","command":"launch",
        "arguments":{"program":program,"stopOnEntry":true}}));
    session.handle(&json!({"type":"request","command":"configurationDone"}));
    session.advance(1);
    session.handle(&json!({"type":"request","command":"stackTrace","seq":3}));
    session.handle(&json!({"type":"request","command":"scopes","seq":4,"arguments":{"frameId":0}}));
    session.settle();
    let sent = session.out.take();
    let stack = sent.iter().find(|m| m["request_seq"] == 3).unwrap();
    assert_eq!(stack["body"]["stackFrames"], json!([]));
    let scopes = sent.iter().find(|m| m["request_seq"] == 4).unwrap();
    assert_eq!(scopes["success"], false);
    assert_eq!(outputs(&sent, "console"), ["value ()\n"]);
}

#[test]
fn a_name_in_three_modules_follows_the_selected_frame() {
    let dir = scratch("frame-globals");
    let program = dir.join("owner.fipe");
    let middle = dir.join("middle.fipe");
    let file = dir.join("main.fipe");
    std::fs::write(
        &program,
        "use middle\nanswer: Integer = 24\nother = 4\nmiddle.work answer\n",
    )
    .unwrap();
    std::fs::write(&middle, "use main as data\n\
        pub answer: Integer = 18\n\
        pub other = 6\n\
        pub work: Integer -> Integer = n => {\n    k = data.twice n\n    k\n}\n").unwrap();
    std::fs::write(&file, "pub answer: Integer = 9\n\
        pub twice: Integer -> Integer = n => {\n    stored = n + 1\n    answer\n}\n").unwrap();
    let sent = drive(&[
        json!({"seq":1,"type":"request","command":"launch","arguments":{"program":program}}),
        json!({"seq":2,"type":"request","command":"setBreakpoints",
            "arguments":{"source":{"path":file},"breakpoints":[{"line":4}]}}),
        json!({"seq":3,"type":"request","command":"configurationDone"}),
        json!({"seq":4,"type":"request","command":"stackTrace"}),
        json!({"seq":5,"type":"request","command":"evaluate","arguments":{"expression":"answer"}}),
        json!({"seq":6,"type":"request","command":"evaluate","arguments":{"expression":"answer","frameId":1}}),
        json!({"seq":7,"type":"request","command":"evaluate","arguments":{"expression":"answer","frameId":2}}),
        json!({"seq":8,"type":"request","command":"scopes","arguments":{"frameId":0}}),
        json!({"seq":9,"type":"request","command":"variables","arguments":{"variablesReference":2}}),
        json!({"seq":10,"type":"request","command":"evaluate","arguments":{"expression":"other"}}),
        json!({"seq":11,"type":"request","command":"continue"}),
    ]);
    let response =
        |seq| &sent.iter().find(|m| m["request_seq"] == seq).unwrap()["body"];
    let frames = response(4)["stackFrames"].as_array().unwrap();
    assert_eq!(frames.len(), 3);
    for (index, (path, answer)) in
        [(file, "9"), (middle, "18"), (program, "24")]
            .into_iter()
            .enumerate()
    {
        assert_eq!(frames[index]["source"]["path"], json!(path));
        assert_eq!(response(5 + index)["result"], answer);
    }
    let globals = &response(8)["scopes"][1];
    assert_eq!(globals["name"], "Globals");
    assert_eq!(globals["variablesReference"], 2);
    let values: Vec<_> = response(9)["variables"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["name"] == "answer")
        .map(|item| item["value"].as_str().unwrap())
        .collect();
    assert_eq!(values, ["24", "9", "18"]);
    // The selected frame has no binding for this name.
    assert_eq!(response(10)["result"], "4");
    assert_eq!(outputs(&sent, "stdout"), ["9\n"]);
}

#[test]
fn the_fault_frame_reads_its_own_module_value() {
    let dir = scratch("fault-globals");
    let program = dir.join("owner.fipe");
    let file = dir.join("main.fipe");
    std::fs::write(
        &program,
        "use main as data\nanswer: Integer = 24\ndata.twice answer\n",
    )
    .unwrap();
    std::fs::write(&file, "pub answer: Integer = 9\npub twice: Integer -> Integer = n => (n).div 0\n").unwrap();
    let sent = drive(&[
        json!({"seq":1,"type":"request","command":"launch","arguments":{"program":program}}),
        json!({"seq":2,"type":"request","command":"configurationDone"}),
        json!({"seq":3,"type":"request","command":"stackTrace"}),
        json!({"seq":4,"type":"request","command":"evaluate","arguments":{"expression":"answer","frameId":0}}),
        json!({"seq":5,"type":"request","command":"continue"}),
    ]);
    let stack = sent.iter().find(|m| m["command"] == "stackTrace").unwrap();
    let frames = stack["body"]["stackFrames"].as_array().unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["source"]["path"], json!(file));
    assert_eq!(frames[0]["name"], "fault");
    let value = sent.iter().find(|m| m["command"] == "evaluate").unwrap();
    assert_eq!(value["body"]["result"], "9");
    assert_eq!(sent.last().unwrap()["event"], "terminated");
}

/// The debugger shows what the init of a module had stored when it stopped
/// with a fault.
#[test]
fn a_fault_in_the_init_of_a_file_shows_the_values_stored_before_it() {
    let dir = scratch("init-fault-globals");
    let program = dir.join("owner.fipe");
    std::fs::write(&program, "use data\ndata.answer\n").unwrap();
    std::fs::write(
        dir.join("data.fipe"),
        "pub answer: Integer = 9\npub half: Integer = answer.div 0\n",
    )
    .unwrap();
    let sent = drive(&[
        json!({"seq":1,"type":"request","command":"launch","arguments":{"program":program}}),
        json!({"seq":2,"type":"request","command":"configurationDone"}),
        json!({"seq":3,"type":"request","command":"evaluate","arguments":{"expression":"answer","frameId":0}}),
        json!({"seq":4,"type":"request","command":"continue"}),
    ]);
    let value = sent.iter().find(|m| m["command"] == "evaluate").unwrap();
    assert_eq!(value["body"]["result"], "9");
}
