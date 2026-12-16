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
