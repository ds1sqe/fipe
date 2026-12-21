//! Workspace symbol matches for types and their children.

use super::*;

#[test]
fn workspace_symbols_list_the_type_before_its_matching_field() {
    let path = directory("workspace-symbols").join("main.fipe");
    let replies = run(&[
        initialize(0, &json!({})),
        open(&path, "type Count { count: I64, size: I64 }\ncounted = 0"),
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "workspace/symbol",
            "params": {"query": "count"},
        }),
    ]);
    let names: Vec<_> = response(&replies, 1)["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|symbol| symbol["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Count", "count", "counted"]);
}
