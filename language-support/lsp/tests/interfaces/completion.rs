//! Completion order for local bindings in blocks and function arms.

use super::*;

fn labels(case: &str, text: &str, line: u32) -> Vec<String> {
    let path = directory(case).join("main.fipe");
    let replies = run(&[
        initialize(0, &json!({})),
        open(&path, text),
        // Complete just after the indented "part" prefix.
        at(1, "textDocument/completion", &path, line, 8),
    ]);
    response(&replies, 1)["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn block_completions_follow_binding_order() {
    let text = "total = {
    partTwo = 2
    partOne = 1
    partOne + partTwo
}";
    assert_eq!(labels("block-locals", text, 3), ["partTwo", "partOne"]);
}

#[test]
fn arm_completions_list_the_pattern_before_the_body_binding() {
    let text = "double = partInput => {
    partCopy = partInput
    partCopy + partInput
}";
    assert_eq!(labels("arm-locals", text, 2), ["partInput", "partCopy"]);
}
