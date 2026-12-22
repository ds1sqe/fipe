//! Offline metadata selection, atomic initialization and recovery from errors.

use super::*;

fn clean(messages: &[Value]) {
    let diagnostics: Vec<_> = messages
        .iter()
        .filter(|m| m["method"] == "textDocument/publishDiagnostics")
        .collect();
    assert!(!diagnostics.is_empty(), "{messages:?}");
    assert!(
        diagnostics
            .iter()
            .all(|m| m["params"]["diagnostics"] == json!([])),
        "{messages:?}"
    );
}

#[test]
fn declaration_messages_count_bytes_even_with_utf16_ranges() {
    let dir = directory("declaration-columns");
    let selected = dir.join("decl.fipi");
    let text = "pub u = \"é 🌱\" + )\r\n";
    fs::write(dir.join("math.fipe"), text).unwrap();
    fs::write(&selected, text).unwrap();
    let options = json!({"declarations":[{"module":"math","path":selected}]});
    for (encoding, start) in [("utf-8", 20), ("utf-16", 17)] {
        let init = |id, settings: &Value| {
            let mut request = initialize(id, settings);
            request["params"]["capabilities"]["general"]["positionEncodings"] =
                json!([encoding]);
            request
        };
        let script = dir.join("entry.fipe");
        let replies = run(&[
            init(1, &json!({"host":dir})),
            init(2, &options),
            init(3, &json!({})),
            open(&script, text),
            json!({
                "jsonrpc":"2.0","id":4,"method":"textDocument/formatting",
                "params":{"textDocument":{"uri":uri(&script)},
                          "options":{"tabSize":4,"insertSpaces":true}}
            }),
        ]);
        for (id, column) in [(1, 21), (2, 21), (4, 17)] {
            let error = &response(&replies, id)["error"]["message"];
            assert!(error.as_str().unwrap().contains(&format!(
                "1:{column}: error[SYN002] syntax.expected:"
            )));
        }
        let diagnostic = &diagnostics_before(&replies, 4, &script)[0];
        assert_eq!(diagnostic["data"]["id"], "SYN002");
        assert_eq!(
            diagnostic["range"]["start"],
            json!({"line":0,"character":start})
        );
    }
}

#[test]
fn offline_metadata_drives_editor_actions_and_preserves_exact_sources() {
    let dir = directory("actions");
    let path = dir.join("arithmetic.fipi");
    let text="## 한글 metadata.\r\npub base = 32\r\npub width: Integer\r\npub f: (n: Integer = width) -> Integer\r\n";
    fs::write(&path, text).unwrap();
    let host = Host::default()
        .with_declaration_files(&[input("demo.math", &path)])
        .unwrap();
    assert_eq!(host.source("demo.math"), Some((path.as_path(), text)));
    let client = dir.join("client.fipe");
    let messages = [
        initialize(
            0,
            &json!({"declarations":[{"module":"demo.math","path":path}]}),
        ),
        open(&client, "use demo.math\n(math.base, math.f)"),
        at(1, "textDocument/hover", &client, 1, 7),
        at(2, "textDocument/definition", &client, 1, 7),
        at(4, "textDocument/hover", &client, 1, 17),
        open(&dir.join("completion.fipe"), "use demo.math\nmath."),
        at(
            3,
            "textDocument/completion",
            &dir.join("completion.fipe"),
            1,
            5,
        ),
    ];
    let replies = run(&messages);
    assert_eq!(
        replies
            .iter()
            .find(|m| m["method"] == "textDocument/publishDiagnostics")
            .unwrap()["params"]["diagnostics"],
        json!([]),
        "{replies:?}"
    );
    assert!(response(&replies, 1)["result"]
        .to_string()
        .contains("pub base = 32"));
    assert!(response(&replies, 4)["result"]
        .to_string()
        .contains("Integer"));
    let definition = &response(&replies, 2)["result"][0];
    assert_eq!(definition["uri"], uri(&path));
    assert_eq!(
        definition["range"],
        json!({"start":{"line":1,"character":4},"end":{"line":1,"character":8}})
    );
    assert!(response(&replies, 3)["result"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["label"] == "base"));
    // Inert provider/build/generator names cannot enter this text-only path.
    for name in ["provider.so", "build.rs", "generator"] {
        fs::write(dir.join(name), "not executable metadata").unwrap();
    }
    assert_eq!(run(&messages), replies);
}

#[test]
fn selected_names_exclude_invalid_siblings_before_parsing() {
    let dir = directory("precedence");
    for (module, source) in [
        ("foo", "use foo\nfoo.answer"),
        ("demo.math", "use demo.math\nmath.answer"),
        ("demo.math", "use demo\ndemo.math.answer"),
    ] {
        let path = dir.join("different-name.fipi");
        fs::write(&path, "pub answer: Integer").unwrap();
        fs::write(
            dir.join(format!("{}.fipe", module.split('.').next().unwrap())),
            "= invalid (",
        )
        .unwrap();
        clean(&run(&[
            initialize(
                0,
                &json!({"declarations":[{"module":module,"path":path}]}),
            ),
            open(&dir.join("client.fipe"), source),
        ]));
    }
}

#[test]
fn duplicate_and_failed_batches_preserve_the_entire_prior_host() {
    let dir = directory("atomic");
    fs::write(dir.join("foo.fipe"), "pub old: Integer").unwrap();
    let host = loader::host(Some(&dir));
    let before = host.declarations.clone();
    let sources = host.sources.clone();
    let first = dir.join("first.fipi");
    let second = dir.join("second.fipi");
    fs::write(&first, "pub answer: Integer").unwrap();
    fs::write(&second, "pub answer: Integer").unwrap();
    for inputs in [
        vec![input("foo", &first)],
        vec![input("new", &first), input("new", &second)],
        vec![input("new", &first), input("new", &first)],
    ] {
        let error = host.with_declaration_files(&inputs).unwrap_err();
        let DeclarationFileProblem::Duplicate { first: prior } = &error.reason
        else {
            panic!("{error}")
        };
        assert!(error.to_string().contains(&prior.display().to_string()));
        assert!(error
            .to_string()
            .contains(&error.input.path.display().to_string()));
        assert_eq!(host.declarations, before);
        assert_eq!(host.sources, sources);
    }
    let missing = dir.join("missing.fipi");
    assert!(host
        .with_declaration_files(&[
            input("new", &first),
            input("missing", &missing)
        ])
        .is_err());
    fs::write(&second, "pub broken: (").unwrap();
    assert!(host
        .with_declaration_files(&[
            input("new", &first),
            input("broken", &second)
        ])
        .is_err());
    assert_eq!(host.declarations, before);
    assert_eq!(host.sources, sources);
    assert!(host.declarations.get_module("new").is_none());
    let nested = host
        .with_declaration_files(&[
            input("demo.math", &first),
            input("demo", &first),
        ])
        .unwrap();
    assert_eq!(nested.sources.len(), 3);
}

#[test]
fn invalid_selection_stays_waiting_until_corrected_without_fallback() {
    let dir = directory("failures");
    let valid = dir.join("ok.fipi");
    fs::write(&valid, "pub answer: Integer").unwrap();
    let syntax = dir.join("syntax.fipi");
    fs::write(&syntax, "## é\r\npub broken: (").unwrap();
    let binary = dir.join("binary.fipi");
    fs::write(&binary, [0xff]).unwrap();
    fs::write(dir.join("foo.fipe"), "pub answer = 42").unwrap();
    let client = dir.join("client.fipe");
    for selected in [
        Value::Null,
        json!({}),
        json!([{}]),
        json!([{"module":"foo","path":4}]),
        json!([{"module":"foo","path":"relative.fipi"}]),
        json!([{"module":"commands","path":valid}]),
        json!([{"module":"BAD","path":valid}]),
        json!([{"module":"foo","path":dir.join("missing.fipi")}]),
        json!([{"module":"foo","path":binary}]),
        json!([{"module":"foo","path":syntax}]),
        json!([{"module":"foo","path":dir.join("foo.fipe")}]),
    ] {
        let replies = run(&[
            initialize(0, &json!({"declarations":selected})),
            open(&client, "1 + 2"),
            at(1, "textDocument/hover", &client, 0, 0),
            initialize(
                2,
                &json!({"declarations":[{"module":"foo","path":valid}]}),
            ),
            open(&client, "use foo\nfoo.answer"),
        ]);
        assert_eq!(
            response(&replies, 0)["error"]["code"],
            -32602,
            "{replies:?}"
        );
        assert_eq!(response(&replies, 1)["error"]["code"], -32002);
        assert!(response(&replies, 2).get("result").is_some());
        clean(&replies);
        assert_eq!(
            replies
                .iter()
                .filter(|m| m["method"] == "textDocument/publishDiagnostics")
                .count(),
            1
        );
    }
    let error = Host::default()
        .with_declaration_files(&[input("foo", &syntax)])
        .unwrap_err();
    assert!(error.to_string().contains(&format!(
        "declaration file foo ({}): 2:14:",
        syntax.display()
    )));
    assert!(
        error
            .to_string()
            .contains("2:14: error[SYN002] syntax.expected: expected a type"),
        "{error}"
    );
    assert_eq!(error.entry(), Some(&fipe_base::error::syn::EXPECTED));
    assert_eq!(error.kind(), Some(fipe_base::error::Kind::Syntax));
    let DeclarationFileProblem::Declarations { text, errors } = error.reason
    else {
        panic!("declaration error")
    };
    assert_eq!(text, "## é\r\npub broken: (");
    assert!(!errors.is_empty());
    assert!(errors[0].span.start >= 7);
    for options in [json!({}), json!({"declarations":[]})] {
        clean(&run(&[initialize(0, &options), open(&client, "1 + 2")]));
    }
}

#[test]
fn legacy_state_survives_failed_host_override_and_client_default_errors_stay_local(
) {
    let dir = directory("legacy");
    fs::write(dir.join("base.fipe"), "pub old: Integer").unwrap();
    let override_dir = dir.join("override");
    fs::create_dir(&override_dir).unwrap();
    fs::write(override_dir.join("new.fipe"), "pub other: Integer").unwrap();
    let mut output = Vec::new();
    let client = dir.join("client.fipe");
    exchange(
        &[
            initialize(
                0,
                &json!({"host":override_dir,"declarations":[{"module":"foo","path":dir.join("missing.fipi")}]}),
            ),
            initialize(1, &json!({})),
            open(&client, "use base\nbase.old"),
        ],
        &Options {
            host: Some(dir.clone()),
        },
        &mut output,
    );
    let replies = decode(output);
    assert_eq!(response(&replies, 0)["error"]["code"], -32602);
    clean(&replies);
    let path = dir.join("default.fipi");
    fs::write(&path, "pub f: (n: Integer = True) -> Integer").unwrap();
    let replies = run(&[
        initialize(
            0,
            &json!({"declarations":[{"module":"config","path":path}]}),
        ),
        open(&client, "use config\nconfig.f"),
    ]);
    let diagnostics = &replies
        .iter()
        .find(|m| m["method"] == "textDocument/publishDiagnostics")
        .unwrap()["params"];
    assert_eq!(diagnostics["uri"], uri(&client));
    assert_eq!(diagnostics["diagnostics"][0]["range"]["start"]["line"], 1);
}

#[test]
fn declaration_file_entries_preserve_the_selected_paths_and_read_cause() {
    use fipe_base::error::{hst, Kind};
    use std::error::Error;

    let dir = directory("entry");
    let host = Host::default();
    for path in [PathBuf::from("relative.fipi"), dir.join("api.fipe")] {
        let error = host
            .with_declaration_files(&[input("api", &path)])
            .unwrap_err();
        assert_eq!(error.entry(), Some(&hst::INTERFACE_PATH));
        assert_eq!(error.kind(), Some(Kind::Usage));
        assert_eq!(error.to_string(), format!(
            "declaration file api ({}): error[HST020] host.interface-path: expected an absolute .fipi filesystem path",
            path.display()
        ));
    }
    let first = dir.join("first \n name.fipi");
    let second = dir.join("second \t name.fipi");
    let duplicate = host
        .with_declaration_files(&[input("api", &first), input("api", &second)])
        .unwrap_err();
    assert_eq!(duplicate.entry(), Some(&hst::INTERFACE_DUPLICATE));
    assert_eq!(duplicate.kind(), Some(Kind::Name));
    assert_eq!(duplicate.input.path, second);
    let message = duplicate.to_string();
    assert!(message
        .contains("error[HST021] host.interface-duplicate: duplicate module"));
    assert!(message.contains("first \\n name.fipi"));
    assert!(message.contains("second \\t name.fipi"));
    assert!(!message.chars().any(char::is_control));

    let absent = dir.join("absent.fipi");
    let read = host
        .with_declaration_files(&[input("api", &absent)])
        .unwrap_err();
    assert_eq!(read.entry(), Some(&hst::INTERFACE_READ));
    assert_eq!(read.kind(), Some(Kind::Io));
    let cause = read.source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(cause.kind(), io::ErrorKind::NotFound);
    assert_eq!(read.to_string(), format!(
        "declaration file api ({}): error[HST022] host.interface-read: cannot read: {cause}",
        absent.display()
    ));
}

#[test]
fn declaration_file_read_detail_stays_on_one_line_and_keeps_its_source() {
    use std::error::Error;

    let selected = input("name\t\r\n", Path::new("한 \t\r\n é.fipi"));
    let detail = "first line\nsecond line\tend\r";
    let error = loader::DeclarationFileError {
        input: selected.clone(),
        reason: DeclarationFileProblem::Read(io::Error::other(detail)),
    };
    let message = error.to_string();
    assert_eq!(
        message,
        concat!(
            r"declaration file name\t\r\n (한 \t\r\n é.fipi): ",
            "error[HST022] host.interface-read: ",
            r"cannot read: first line\nsecond line\tend\r"
        )
    );
    assert_eq!(error.input, selected);
    let cause = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(cause.to_string(), detail);
}

#[cfg(unix)]
#[test]
fn host_errors_show_each_path_and_keep_the_declarations_in_order() {
    let root = directory("host-list");
    let dir = root.join("host é\\n\t");
    fs::create_dir(&dir).unwrap();
    // Without this file (macOS refuses the name) its row is left out.
    let raw = common::file_named_by_bytes(&dir, b"bad\xff.fipe", "");
    for name in [
        "bad\nname.fipe",
        r"bad\nname.fipe",
        "bad�.fipe",
        r"bad\xff.fipe",
    ] {
        fs::write(dir.join(name), "").unwrap();
    }
    fs::write(
        dir.join("commands.fipe"),
        "pub n: Integer\npub n: Integer\n",
    )
    .unwrap();
    fs::write(dir.join("read.fipe"), [255]).unwrap();
    fs::write(dir.join("two.fipe"), "pub a: =\npub b: =\n").unwrap();
    let replies = run(&[
        initialize(1, &json!({"host":dir})),
        initialize(2, &json!({})),
    ]);
    let message = &response(&replies, 1)["error"];
    assert_eq!(message["code"], -32602);
    let text = message["message"].as_str().unwrap();
    let shown = fipe_host::display_path(&dir);
    assert!(text.starts_with(&format!("host {shown}: ")));
    assert!(!text.chars().any(fipe_base::error::needs_field_escape));
    let mut expected = vec![
        r"bad\xff.fipe: error[HST019]",
        "commands.fipe:2:5: error[DCL008]",
        r"bad\nname.fipe: error[DCL001]",
        r"bad\\nname.fipe: error[DCL001]",
        r"bad\\xff.fipe: error[DCL001]",
        "bad�.fipe: error[DCL001]",
        "read.fipe: error[HST019]",
        "two.fipe:1:8: error[SYN002]",
        "two.fipe:2:8: error[SYN002]",
    ];
    if raw.is_none() {
        expected.remove(0);
    }
    let rows = text.split("; ").collect::<Vec<_>>();
    assert_eq!(rows.len(), expected.len(), "{text}");
    for (row, suffix) in rows.iter().zip(expected) {
        assert!(row.contains(&format!("{shown}/{suffix}")), "{row}");
        assert_eq!(row.matches("error[").count(), 1);
    }
    let host = loader::host(Some(&dir));
    assert_eq!(text, format!("host {shown}: {}", host.errors.join("; ")));
    let analysis =
        fipe_lsp::analysis::Analysis::new("1", None, &host, &|_| None);
    assert_eq!(analysis.diagnostics.len(), host.errors.len());
    for ((span, detail), reason) in
        analysis.diagnostics.iter().zip(&host.errors)
    {
        assert_eq!(*span, (0, 0));
        assert_eq!(*detail, format!("host declarations: {reason}"));
    }
    assert!(response(&replies, 2)["result"].is_object());
}

#[cfg(unix)]
#[test]
fn declaration_file_refusals_distinguish_path_spellings_and_keep_reload_details(
) {
    let root = directory("paths");
    let one = root.join("a\nname.fipi");
    let two = root.join(r"a\nname.fipi");
    let selected = |path: &Path| json!({"module":"api","path":path});
    let options = |path: &Path| json!({"declarations":[selected(path)]});
    fs::write(&two, "pub n: Integer\n").unwrap();
    let replies = run(&[
        initialize(1, &json!({"declarations":[selected(&one),selected(&two)]})),
        initialize(2, &options(&one)),
        initialize(3, &options(&two)),
        open(&two, "pub n: =\n"),
    ]);
    let first = response(&replies, 1)["error"]["message"].as_str().unwrap();
    assert!(first.contains(r"a\\nname.fipi): error[HST021]"));
    assert!(first.ends_with(r"a\nname.fipi"));
    let second = response(&replies, 2)["error"]["message"].as_str().unwrap();
    assert!(second.contains(r"a\nname.fipi): error[HST022]"));
    assert!(response(&replies, 3)["result"].is_object());
    let published = replies
        .iter()
        .find(|item| {
            item["params"]["diagnostics"][0]["code"] == "syntax.expected"
        })
        .unwrap();
    assert_eq!(
        published["params"]["diagnostics"][0]["message"],
        format!(
        "declaration file api ({}): error[SYN002] syntax.expected: expected a type",
        two.display()
    )
    );
}
