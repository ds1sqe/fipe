//! Reloads after watched and unsaved edits, deletion and alias changes.

use super::*;
use fipe_base::error::{dcl, hst, syn, Entry};

fn reload_entry(
    replies: &[Value],
    id: u64,
    path: &Path,
    client: &Path,
    entry: &Entry,
) {
    let source = &diagnostics_before(replies, id, path)[0];
    let notice = diagnostics_before(replies, id, client)
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    for diagnostic in [source, notice] {
        assert_eq!(diagnostic["code"], entry.code);
        assert_eq!(diagnostic["data"], json!({"id":entry.id}));
        assert_eq!(diagnostic["severity"], 1);
        assert_eq!(diagnostic["source"], "fipe");
        let message = diagnostic["message"].as_str().unwrap();
        assert!(
            message.contains(&format!("{}: ", entry.label())),
            "{message}"
        );
        assert_eq!(message.matches("error[").count(), 1, "{message}");
        assert!(!message.chars().any(char::is_control));
    }
    assert_eq!(
        notice["range"],
        json!({
            "start":{"line":0,"character":0},"end":{"line":0,"character":0}
        })
    );
}

#[test]
fn watched_batches_commit_together_and_navigation_never_uses_unseen_disk_text()
{
    let dir = directory("reload-batch");
    let first = dir.join("first.fipi");
    let second = dir.join("second.fipi");
    fs::write(&first, "pub item: Integer").unwrap();
    fs::write(&second, "pub item: Integer").unwrap();
    fs::write(dir.join("demo.fipe"), "= malformed (").unwrap();
    let legacy_dir = dir.join("legacy");
    fs::create_dir(&legacy_dir).unwrap();
    let legacy_path = legacy_dir.join("legacy.fipe");
    fs::write(&legacy_path, "pub value: Integer").unwrap();
    let client = dir.join("client.fipe");
    let legacy = dir.join("legacy-client.fipe");
    let replies = scripted(
        &[
            initialize(
                0,
                &json!({"declarations":[{"module":"demo.math","path":first},{"module":"other","path":second}]}),
            ),
            open(&client, "use demo.math\nuse other\n(math.item, other.item)"),
            open(&legacy, "use legacy\nlegacy.value"),
            at(10, "textDocument/definition", &client, 2, 7),
            watched(&uri(&first), 2),
            at(1, "textDocument/hover", &client, 2, 7),
            at(2, "textDocument/definition", &client, 2, 7),
            at(6, "textDocument/definition", &legacy, 1, 8),
            at(3, "textDocument/definition", &client, 2, 19),
            watched(&uri(&second), 2),
            at(4, "textDocument/hover", &client, 2, 7),
            at(5, "textDocument/definition", &client, 2, 7),
            at(7, "textDocument/hover", &legacy, 1, 8),
        ],
        vec![
            (
                0,
                vec![
                    DiskEdit::Write(
                        first.clone(),
                        b"## updated\npub item: String".to_vec(),
                    ),
                    DiskEdit::Write(second.clone(), b"pub item: (".to_vec()),
                    DiskEdit::Write(
                        legacy_path,
                        b"pub replacement: String".to_vec(),
                    ),
                ],
            ),
            (
                3,
                vec![DiskEdit::Write(
                    second.clone(),
                    b"pub item: String".to_vec(),
                )],
            ),
        ],
        &Options {
            host: Some(legacy_dir),
        },
    );
    no_location(&replies, 10);
    stale(&replies, 1, &client);
    assert!(response(&replies, 1)["result"]
        .to_string()
        .contains("Integer"));
    no_location(&replies, 2);
    no_location(&replies, 3);
    assert!(!response(&replies, 6)["result"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!diagnostics_before(&replies, 1, &second)
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(diagnostics_before(&replies, 4, &client), &json!([]));
    assert_eq!(diagnostics_before(&replies, 4, &second), &json!([]));
    assert!(response(&replies, 4)["result"]
        .to_string()
        .contains("String"));
    assert_eq!(
        response(&replies, 5)["result"][0]["range"]["start"]["line"],
        1
    );
    assert!(response(&replies, 7)["result"]
        .to_string()
        .contains("Integer"));
}

#[test]
fn unsaved_declaration_files_override_disk_and_recover_after_invalid_edits_and_deletion(
) {
    for utf8 in [true, false] {
        let dir = directory(if utf8 {
            "buffers-utf8"
        } else {
            "buffers-utf16"
        });
        let path = dir.join("api.fipi");
        fs::write(&path, "pub item: Integer").unwrap();
        let client = dir.join("client.fipe");
        let mut init = initialize(
            0,
            &json!({"declarations":[{"module":"api","path":path}]}),
        );
        if !utf8 {
            init["params"]["capabilities"]["general"]["positionEncodings"] =
                json!([]);
        }
        let invalid = "## Ω\r\npub item: (name: String = \"🚀\") -> (";
        let incremental = json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri(&path),"version":3},"contentChanges":[{"range":{"start":{"line":1,"character":10},"end":{"line":1,"character":13}},"text":"Integer"}]}});
        let replies = scripted(
            &[
                init,
                open(&client, "use api\napi.item"),
                open(&path, "## Ω\r\npub item: String\r\n"),
                at(1, "textDocument/hover", &client, 1, 5),
                watched(&uri(&path), 3),
                at(2, "textDocument/definition", &client, 1, 5),
                at(20, "textDocument/hover", &path, 1, 5),
                changed(&path, "## Ω\r\npub item: F64\r\n"),
                at(3, "textDocument/hover", &client, 1, 5),
                incremental,
                at(4, "textDocument/hover", &client, 1, 5),
                changed(&path, invalid),
                at(5, "textDocument/definition", &client, 1, 5),
                changed(&path, "## Ω\r\npub item: String\r\n"),
                at(6, "textDocument/definition", &client, 1, 5),
                close(&path),
                at(7, "textDocument/definition", &client, 1, 5),
                watched(&uri(&path), 1),
                at(8, "textDocument/hover", &client, 1, 5),
                at(9, "textDocument/definition", &client, 1, 5),
            ],
            vec![
                (1, vec![DiskEdit::Remove(path.clone())]),
                (
                    7,
                    vec![DiskEdit::Write(
                        path.clone(),
                        b"pub item: F64".to_vec(),
                    )],
                ),
            ],
            &Options::default(),
        );
        assert!(response(&replies, 1)["result"]
            .to_string()
            .contains("String"));
        assert_eq!(response(&replies, 2)["result"][0]["uri"], uri(&path));
        assert_eq!(
            response(&replies, 2)["result"][0]["range"]["start"]["line"],
            1
        );
        assert!(response(&replies, 20)["result"].is_null());
        assert!(response(&replies, 3)["result"].to_string().contains("F64"));
        assert!(response(&replies, 4)["result"]
            .to_string()
            .contains("Integer"));
        no_location(&replies, 5);
        stale(&replies, 5, &client);
        reload_entry(&replies, 5, &path, &client, &syn::EXPECTED);
        let errors = diagnostics_before(&replies, 5, &path);
        assert!(!errors.as_array().unwrap().is_empty());
        let line = invalid.lines().last().unwrap();
        let expected = if utf8 {
            line.len()
        } else {
            line.encode_utf16().count()
        };
        assert_eq!(
            errors[0]["range"]["start"]["character"], expected,
            "{errors}"
        );
        assert_eq!(diagnostics_before(&replies, 6, &client), &json!([]));
        assert_eq!(
            response(&replies, 6)["result"][0]["range"]["start"]["line"],
            1
        );
        no_location(&replies, 7);
        stale(&replies, 7, &client);
        reload_entry(&replies, 7, &path, &client, &hst::INTERFACE_READ);
        assert_eq!(diagnostics_before(&replies, 8, &client), &json!([]));
        assert!(response(&replies, 8)["result"].to_string().contains("F64"));
        assert_eq!(
            response(&replies, 9)["result"][0]["range"]["start"]["line"],
            0
        );
    }
}

#[test]
fn invalid_bytes_deleted_paths_and_unselected_events_never_discover_or_fall_back(
) {
    let dir = directory("reload-errors");
    let path = dir.join("api.fipi");
    fs::write(&path, "pub item: Integer").unwrap();
    fs::write(dir.join("api.fipe"), "pub item = 42").unwrap();
    let unselected = dir.join("extra.fipi");
    fs::write(&unselected, "pub new: Integer").unwrap();
    let client = dir.join("client.fipe");
    let encoded = uri(&path).replace("api.fipi", "%61pi.fipi");
    let replies = scripted(
        &[
            initialize(
                0,
                &json!({"declarations":[{"module":"api","path":path}]}),
            ),
            open(&client, "use api\napi.item"),
            watched(&uri(&path), 2),
            at(1, "textDocument/definition", &client, 1, 5),
            watched(&uri(&path), 3),
            at(2, "textDocument/definition", &client, 1, 5),
            watched(&uri(&unselected), 1),
            json!({"jsonrpc":"2.0","method":"workspace/didChangeWatchedFiles","params":{"changes":[null,{}, {"uri":4}, {"uri":uri(&path)}, {"uri":uri(&path),"type":"bad"}, {"uri":uri(&path),"type":4}]}}),
            at(3, "textDocument/definition", &client, 1, 5),
            watched(&encoded, 1),
            at(4, "textDocument/definition", &client, 1, 5),
            open(&dir.join("other.fipe"), "use extra\nextra.new"),
            at(5, "textDocument/hover", &client, 1, 5),
        ],
        vec![
            (0, vec![DiskEdit::Write(path.clone(), vec![0xff])]),
            (1, vec![DiskEdit::Remove(path.clone())]),
            (
                2,
                vec![DiskEdit::Write(
                    path.clone(),
                    b"pub item: String".to_vec(),
                )],
            ),
        ],
        &Options::default(),
    );
    for id in [1, 2, 3] {
        no_location(&replies, id);
        stale(&replies, id, &client);
        reload_entry(&replies, id, &path, &client, &hst::INTERFACE_READ);
    }
    assert_eq!(
        diagnostics_before(&replies, 1, &path)[0]["range"],
        json!({"start":{"line":0,"character":0},"end":{"line":0,"character":0}})
    );
    assert_eq!(diagnostics_before(&replies, 4, &client), &json!([]));
    assert!(!response(&replies, 4)["result"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!diagnostics_before(&replies, 5, &dir.join("other.fipe"))
        .as_array()
        .unwrap()
        .is_empty());
}

#[cfg(unix)]
#[test]
fn original_canonical_aliases_share_selection_and_retargeting_is_explicit() {
    let dir = directory("aliases");
    let target = dir.join("target-a.fipi");
    let alternate = dir.join("target-b.fipi");
    let path = dir.join("selected \n text.fipi");
    fs::write(&target, "pub item: Integer").unwrap();
    fs::write(&alternate, "pub item: F64").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let client = dir.join("client.fipe");
    let canonical = uri(&target).replace("target-a", "target-%61");
    let replies = scripted(
        &[
            initialize(
                0,
                &json!({"declarations":[{"module":"demo.math","path":path},{"module":"demo.other","path":path}]}),
            ),
            open(&client, "use demo.math\n(math.item, demo.other.item)"),
            open(&path, "pub item: Integer"),
            open(&target, "pub item: String"),
            at(1, "textDocument/definition", &client, 1, 7),
            close(&target),
            at(2, "textDocument/definition", &client, 1, 7),
            changed(&path, "pub item: String"),
            open(&target, "pub item: String"),
            at(3, "textDocument/hover", &client, 1, 23),
            watched(&canonical, 3),
            at(4, "textDocument/definition", &client, 1, 7),
            watched(&uri(&path), 2),
            at(5, "textDocument/definition", &client, 1, 7),
        ],
        vec![
            (3, vec![DiskEdit::Remove(target.clone())]),
            (4, vec![DiskEdit::Relink(path.clone(), alternate)]),
        ],
        &Options::default(),
    );
    no_location(&replies, 1);
    stale(&replies, 1, &client);
    reload_entry(&replies, 1, &path, &client, &hst::INTERFACE_BUFFERS);
    let error = diagnostics_before(&replies, 1, &path)[0]["message"]
        .as_str()
        .unwrap();
    assert!(error.contains("selected \\n text.fipi"));
    assert!(
        error.contains(&uri(&path)) && error.contains(&uri(&target)),
        "{error}"
    );
    assert_eq!(response(&replies, 2)["result"][0]["uri"], uri(&path));
    assert_eq!(diagnostics_before(&replies, 3, &client), &json!([]));
    assert!(response(&replies, 3)["result"]
        .to_string()
        .contains("String"));
    assert_eq!(response(&replies, 4)["result"][0]["uri"], uri(&path));
    no_location(&replies, 5);
    stale(&replies, 5, &client);
    reload_entry(&replies, 5, &path, &client, &hst::INTERFACE_TARGET);
    assert!(diagnostics_before(&replies, 5, &path)[0]["message"]
        .as_str()
        .unwrap()
        .contains("selected target changed"));
}

#[test]
fn reloaded_exports_and_docs_reach_completion_without_declaration_file_script_features(
) {
    let dir = directory("reload-completion");
    let path = dir.join("api.fipi");
    let client = dir.join("client.fipe");
    fs::write(&path, "pub old: Integer").unwrap();
    let updated = "##\r\n\r\n## Fresh after reload.\r\npub fresh: String\r\n";
    let replies = scripted(
        &[
            initialize(
                0,
                &json!({"declarations":[{"module":"api","path":path}]}),
            ),
            open(&client, "use api\napi."),
            at(1, "textDocument/completion", &client, 1, 4),
            watched(&uri(&path), 2),
            at(2, "textDocument/completion", &client, 1, 4),
            changed(&client, "use api\napi.fresh"),
            at(3, "textDocument/hover", &client, 1, 6),
            at(4, "textDocument/definition", &client, 1, 6),
            open(&path, updated),
            json!({"jsonrpc":"2.0","id":5,"method":"textDocument/formatting","params":{"textDocument":{"uri":uri(&path)},"options":{"tabSize":4,"insertSpaces":true}}}),
        ],
        vec![(
            0,
            vec![DiskEdit::Write(path.clone(), updated.as_bytes().to_vec())],
        )],
        &Options::default(),
    );
    for (id, expected, absent) in [(1, "old", "fresh"), (2, "fresh", "old")] {
        let items = response(&replies, id)["result"].as_array().unwrap();
        assert!(items.iter().any(|item| item["label"] == expected));
        assert!(!items.iter().any(|item| item["label"] == absent));
    }
    assert!(response(&replies, 3)["result"]
        .to_string()
        .contains("Fresh after reload."));
    assert_eq!(
        response(&replies, 4)["result"][0]["range"]["start"]["line"],
        3
    );
    assert_eq!(response(&replies, 5)["error"]["code"], -32803);
    assert!(response(&replies, 5)["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("error[CLI144] cli.lsp.format-interface:"));
    assert_eq!(diagnostics_before(&replies, 5, &path), &json!([]));
}

#[test]
fn duplicate_declaration_reports_the_entry_on_reload() {
    let dir = directory("duplicate-declaration");
    let path = dir.join("api.fipi");
    fs::write(&path, "x = 1").unwrap();
    let replies = run(&[
        initialize(0, &json!({"declarations":[{"module":"api","path":path}]})),
        open(&path, "x = 1\nx = 2"),
        at(1, "textDocument/hover", &path, 0, 0),
    ]);
    let error = &diagnostics_before(&replies, 1, &path)[0];
    assert_eq!(error["code"], "decl.duplicate");
    assert_eq!(error["data"]["id"], "DCL008");
    assert_eq!(error["range"]["start"], json!({"line":1,"character":0}));
    assert_eq!(error["message"], format!("declaration file api ({}): error[DCL008] decl.duplicate: already declared: first declared at 1:1", path.display()));
}

#[test]
fn selected_declarations_keep_order_and_the_client_counts_the_rest() {
    let dir = directory("ordered");
    let path = dir.join("api.fipi");
    let client = dir.join("client.fipe");
    fs::write(&path, "pub item: Integer").unwrap();
    let replies = run(&[
        initialize(0, &json!({"declarations":[{"module":"api","path":path}]})),
        open(&client, "use api\napi.item"),
        at(1, "textDocument/definition", &client, 1, 5),
        open(&path, "x = 1\nx = 2\n1\nx = 3"),
        at(2, "textDocument/definition", &client, 1, 5),
        changed(&path, "x = 1\n1\nx = 2"),
        at(3, "textDocument/definition", &client, 1, 5),
        changed(&path, "pub item: Integer"),
        at(4, "textDocument/definition", &client, 1, 5),
    ]);
    let duplicate = &dcl::DUPLICATE;
    let line = &dcl::NOT_DECLARATION;
    for (id, expected) in [
        (2, &[duplicate, line, duplicate][..]),
        (3, &[line, duplicate][..]),
    ] {
        no_location(&replies, id);
        reload_entry(&replies, id, &path, &client, expected[0]);
        let errors =
            diagnostics_before(&replies, id, &path).as_array().unwrap();
        assert_eq!(errors.len(), expected.len());
        for (index, entry) in expected.iter().enumerate() {
            let error = &errors[index];
            assert_eq!(error["code"], entry.code);
            assert_eq!(error["data"], json!({"id": entry.id}));
            assert_eq!(
                error["range"],
                json!({
                    "start":{"line":index+1,"character":0},
                    "end":{"line":index+1,"character":1}
                })
            );
        }
        let notices = diagnostics_before(&replies, id, &client)
            .as_array()
            .unwrap();
        assert_eq!(notices.len(), 1);
        let message = notices[0]["message"].as_str().unwrap();
        assert!(message.contains("2:1: error["));
        assert!(
            message.ends_with(&format!("(and {} more)", expected.len() - 1))
        );
    }
    assert_eq!(diagnostics_before(&replies, 4, &client), &json!([]));
    assert_eq!(diagnostics_before(&replies, 4, &path), &json!([]));
    let before = &response(&replies, 1)["result"];
    assert_eq!(before[0]["uri"], uri(&path));
    assert_eq!(&response(&replies, 4)["result"], before);
}
