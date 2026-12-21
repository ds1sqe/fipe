//! Hover links and documentation destinations for shared names and edited sources.

use super::*;

#[test]
fn definitions_and_hover_links_prefer_the_field_before_the_impl_member() {
    let path = directory("member-spans").join("main.fipe");
    let text = "type Box { value: I64 }
impl Box { value = self => 1 }
## See [`Box.value`].
keep = x => x
keep 1";
    let replies = run(&[
        initialize(0, &json!({})),
        open(&path, text),
        at(1, "textDocument/definition", &path, 2, 14),
        at(2, "textDocument/hover", &path, 4, 1),
    ]);
    let location = |line: u32| {
        json!({"uri": uri(&path), "range": {
            "start": {"line": line, "character": 11},
            "end": {"line": line, "character": 16},
        }})
    };
    assert_eq!(
        response(&replies, 1)["result"],
        json!([location(0), location(1)])
    );
    let card = response(&replies, 2)["result"]["contents"]["value"]
        .as_str()
        .unwrap();
    assert!(
        card.contains(&format!("[`Box.value`](<{}#L1,12>)", uri(&path))),
        "{card}"
    );
}

#[test]
fn typed_doc_destinations_use_selected_sources_and_drop_stale_locations() {
    let dir = directory("typed-doc-members");
    let path = dir.join("api.fipi");
    let text = "pub type Box { pub value: I64 }\npub item: Box\n## Original [`item.value`].\npub get: I64 -> I64\n";
    fs::write(&path, text).unwrap();
    let client = dir.join("client.fipe");
    let replies = run(&[
        initialize(0, &json!({"declarations":[{"module":"api","path":path}]})),
        open(
            &client,
            "use api\n## [`api.item.value`]\nf = x => x\nf 1\napi.get 1",
        ),
        at(1, "textDocument/definition", &client, 1, 14),
        at(2, "textDocument/hover", &client, 4, 5),
        at(3, "textDocument/hover", &client, 3, 0),
        open(&path, text),
        at(6, "textDocument/definition", &path, 2, 19),
        at(7, "textDocument/hover", &path, 2, 19),
        changed(&path, "pub type Box {"),
        at(4, "textDocument/definition", &client, 1, 14),
        at(5, "textDocument/hover", &client, 3, 0),
    ]);
    assert_eq!(response(&replies, 1)["result"][0]["uri"], uri(&path));
    assert_eq!(
        response(&replies, 1)["result"][0]["range"],
        json!({"start":{"line":0,"character":19},"end":{"line":0,"character":24}})
    );
    for (id, spelling) in [(2, "item.value"), (3, "api.item.value")] {
        let card = response(&replies, id)["result"]["contents"]["value"]
            .as_str()
            .unwrap();
        assert!(
            card.contains(&format!("[`{spelling}`](<{}#L1,20>)", uri(&path))),
            "{card}"
        );
    }
    no_location(&replies, 4);
    no_location(&replies, 6);
    assert!(response(&replies, 7)["result"].is_null());
    let card = response(&replies, 5)["result"]["contents"]["value"]
        .as_str()
        .unwrap();
    assert!(card.contains("[`api.item.value`]"), "{card}");
    assert!(!card.contains("api.fipi#"), "{card}");
}

#[test]
fn caller_hover_links_supplied_home_written_methods_and_chained_results() {
    let dir = directory("typed-doc-home-methods");
    let path = dir.join("api.fipi");
    let text = "pub type Leaf { pub value: I64, hidden: I64 }\r\npub type Box<T> { pub child: T }\r\npub item: Box<Leaf>\r\nimpl Box<T> { pub get = self => self.child,\r\nsecret = self => self.child }\r\n## Original [`item.get.value`] [`item.secret.hidden`].\r\npub keep: I64 -> I64\r\n";
    fs::write(&path, text).unwrap();
    let client = dir.join("client.fipe");
    let replies = run(&[
        initialize(0, &json!({"declarations":[{"module":"api","path":path}]})),
        open(&client, "use api\napi.keep 1\n## [`api.item.get.value`] [`api.item.secret.hidden`]\nf = x => x"),
        at(1, "textDocument/hover", &client, 1, 5),
        at(2, "textDocument/definition", &client, 2, 14),
        at(3, "textDocument/definition", &client, 2, 46),
    ]);
    let card = response(&replies, 1)["result"]["contents"]["value"]
        .as_str()
        .unwrap();
    for (name, target) in
        [("item.get.value", "L1,21"), ("item.secret.hidden", "L1,33")]
    {
        assert!(
            card.contains(&format!("[`{name}`](<{}#{target}>)", uri(&path))),
            "{card}"
        );
    }
    assert_eq!(response(&replies, 2)["result"][0]["uri"], uri(&path));
    assert_eq!(
        response(&replies, 2)["result"][0]["range"],
        json!({"start":{"line":3,"character":18},"end":{"line":3,"character":21}})
    );
    no_location(&replies, 3);
}

#[test]
fn hover_markdown_uses_declaration_scope_and_guards_stale_owners() {
    for utf8 in [true, false] {
        let dir = directory(if utf8 {
            "hover-doc-utf8"
        } else {
            "hover-doc-utf16"
        });
        let path = dir.join("한 api#1.fipi");
        let source = "## Module [`call`].\r\n\r\n## **Box** [`Self.value`].\r\npub type Box { pub value: I64 }\r\n## **Run** [`Box`] [`Box.value`] [`call`] [`len`] [`missing`].\r\n## - x: Value [`Box.value`].\r\npub call: (x: I64 = 1) -> I64\r\n## Text.\r\npub text: (x: String = \"````\") -> String\r\n";
        fs::write(&path, source).unwrap();
        let client = dir.join("client.fipe");
        let mut init = initialize(
            0,
            &json!({"declarations":[{"module":"api","path":path}]}),
        );
        if !utf8 {
            init["params"]["capabilities"]["general"]["positionEncodings"] =
                json!([]);
        }
        let replies = scripted(
            &[
                init,
                open(
                    &client,
                    "use api\nuse api.Box\napi.call -x=1\napi.text\n",
                ),
                at(1, "textDocument/hover", &client, 0, 5),
                at(2, "textDocument/hover", &client, 2, 6),
                at(3, "textDocument/hover", &client, 2, 11),
                at(4, "textDocument/hover", &client, 3, 6),
                at(5, "textDocument/hover", &client, 1, 9),
                at(6, "textDocument/hover", &client, 2, 6),
                open(&path, source),
                at(7, "textDocument/hover", &client, 2, 6),
                changed(&path, "pub call: ("),
                at(8, "textDocument/hover", &client, 2, 6),
                changed(&path, source),
                at(9, "textDocument/hover", &client, 2, 6),
            ],
            vec![(5, vec![DiskEdit::Remove(path.clone())])],
            &Options::default(),
        );
        let shown = |id| {
            response(&replies, id)["result"]["contents"]["value"]
                .as_str()
                .unwrap()
        };
        let source_uri = uri(&path);
        assert!(
            shown(1).contains(&format!("Module [`call`](<{source_uri}#L7,5>)")),
            "{}",
            shown(1)
        );
        for id in [2, 7, 9] {
            let card = shown(id);
            assert!(card.contains("\n```\n\n**Run**"), "{card}");
            assert!(
                card.contains(&format!("[`Box`](<{source_uri}#L4,10>)")),
                "{card}"
            );
            assert!(
                card.contains(&format!("[`call`](<{source_uri}#L7,5>)")),
                "{card}"
            );
            assert!(card.contains("[`missing`]"), "{card}");
        }
        assert!(
            shown(3).contains(&format!(
                "- x: Value [`Box.value`](<{source_uri}#L4,20>)"
            )),
            "{}",
            shown(3)
        );
        assert!(!shown(3).contains("**Run**"), "{}", shown(3));
        assert!(shown(4).starts_with("`````fipe\n"), "{}", shown(4));
        assert!(shown(4).contains("\n`````\n\nText."), "{}", shown(4));
        assert!(
            shown(5).contains(&format!(
                "**Box** [`Self.value`](<{source_uri}#L4,20>)"
            )),
            "{}",
            shown(5)
        );
        for id in [6, 8] {
            assert!(shown(id).contains("**Run** [`Box`]"), "{}", shown(id));
            assert!(!shown(id).contains("(<"), "{}", shown(id));
        }
    }
}
