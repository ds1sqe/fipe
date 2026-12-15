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
