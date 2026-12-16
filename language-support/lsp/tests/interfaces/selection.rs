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
fn offline_metadata_drives_editor_actions_and_preserves_exact_sources() {
    let dir = directory("actions");
    let path = dir.join("arithmetic.fipi");
    let text="## 한글 metadata.\r\npub base = 32\r\npub width: Integer\r\npub f: (n: Integer = width) -> Integer\r\n";
    fs::write(&path, text).unwrap();
    let host = Host::default()
        .with_interfaces(&[input("demo.math", &path)])
        .unwrap();
    assert_eq!(host.source("demo.math"), Some((path.as_path(), text)));
    let client = dir.join("client.fipe");
    let messages = [
        initialize(
            0,
            &json!({"interfaces":[{"module":"demo.math","path":path}]}),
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
                &json!({"interfaces":[{"module":module,"path":path}]}),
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
        let error = host.with_interfaces(&inputs).unwrap_err();
        let InterfaceProblem::Duplicate { first: prior } = &error.reason else {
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
        .with_interfaces(&[input("new", &first), input("missing", &missing)])
        .is_err());
    fs::write(&second, "pub broken: (").unwrap();
    assert!(host
        .with_interfaces(&[input("new", &first), input("broken", &second)])
        .is_err());
    assert_eq!(host.declarations, before);
    assert_eq!(host.sources, sources);
    assert!(host.declarations.get_module("new").is_none());
    let nested = host
        .with_interfaces(&[input("demo.math", &first), input("demo", &first)])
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
            initialize(0, &json!({"interfaces":selected})),
            open(&client, "1 + 2"),
            at(1, "textDocument/hover", &client, 0, 0),
            initialize(
                2,
                &json!({"interfaces":[{"module":"foo","path":valid}]}),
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
        .with_interfaces(&[input("foo", &syntax)])
        .unwrap_err();
    assert!(error
        .to_string()
        .contains(&format!("interface foo ({}): 2:14:", syntax.display())));
    assert!(
        error
            .to_string()
            .contains("2:14: error[SYN002] syntax.expected: expected a type"),
        "{error}"
    );
    let InterfaceProblem::Declarations { text, errors } = error.reason else {
        panic!("declaration error")
    };
    assert_eq!(text, "## é\r\npub broken: (");
    assert!(!errors.is_empty());
    assert!(errors[0].span.start >= 7);
    for options in [json!({}), json!({"interfaces":[]})] {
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
                &json!({"host":override_dir,"interfaces":[{"module":"foo","path":dir.join("missing.fipi")}]}),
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
        initialize(0, &json!({"interfaces":[{"module":"config","path":path}]})),
        open(&client, "use config\nconfig.f"),
    ]);
    let diagnostics = &replies
        .iter()
        .find(|m| m["method"] == "textDocument/publishDiagnostics")
        .unwrap()["params"];
    assert_eq!(diagnostics["uri"], uri(&client));
    assert_eq!(diagnostics["diagnostics"][0]["range"]["start"]["line"], 1);
}
