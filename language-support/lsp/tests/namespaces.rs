//! Nested host declarations work from files and through editor operations.
use fipe_lex::lex;
use fipe_lsp::{actions::complete, analysis::Analysis, loader};
use fipe_parse::parse;
use fipe_semantic::resolve;
use std::{fs, path::Path};

#[test]
fn dotted_host_files_check_navigate_and_complete() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-namespaces");
    fs::create_dir_all(&dir).unwrap();
    let source = "##\n\n## Open text.\npub new: (handle: Integer) -> Integer";
    fs::write(dir.join("text.open.fipe"), source).unwrap();
    fs::write(dir.join("client.open.fipe"), source).unwrap();
    let host = loader::host(Some(&dir));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let analyse = |text: &str| Analysis::new(text, None, &host, &|_| None);
    for text in ["use text.open\nopen.new 1", "use text\ntext.open.new 1"] {
        let analysis = analyse(text);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let offset = text.rfind("new").unwrap();
        assert!(analysis.hover(&host, offset).unwrap().contains("Integer"));
        let (_, target) = analysis.target_at(offset).unwrap();
        assert_eq!(analysis.definition(&host, &target).len(), 1);
    }
    let root_import = analyse("use text");
    assert_eq!(
        root_import.hover(&host, 5).as_deref(),
        Some("host module text")
    );
    for (text, expected) in [
        ("use text.", "open"),
        ("text.open.", "new"),
        ("use text.open\nopen.", "new"),
        ("text.open.new -", "-handle="),
    ] {
        let analysis = analyse(text);
        let offered =
            complete::complete(&analysis, &host, None, text.len(), &analyse);
        assert!(
            offered.iter().any(|item| item.label == expected),
            "{text}: {offered:?}"
        );
    }
}

#[test]
fn selected_host_failures_are_reported() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-host-missing");
    let _ = fs::remove_dir_all(&path);
    let host = loader::host(Some(&path));
    assert!(
        !host.errors.is_empty(),
        "missing selected directory was ignored"
    );
}

#[test]
fn host_loading_keeps_read_and_located_declaration_errors() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-host-errors");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    assert!(loader::host(None).errors.is_empty());
    assert!(loader::host(Some(&dir)).errors.is_empty());
    fs::write(dir.join("bytes.fipe"), [255]).unwrap();
    fs::write(dir.join("bad.fipe"), "pub ???").unwrap();
    let host = loader::host(Some(&dir));
    assert!(
        host.errors.iter().any(|error| error.contains(
            "bytes.fipe: error[HST019] host.configuration: cannot read:"
        )),
        "{:?}",
        host.errors
    );
    assert!(
        host.errors
            .iter()
            .any(|error| error.contains("bad.fipe:1:")),
        "{:?}",
        host.errors
    );
    let host = loader::host(Some(&dir.join("bytes.fipe")));
    assert!(host.errors[0]
        .contains("error[HST019] host.configuration: cannot enumerate:"));
}

#[test]
fn selected_import_names_aliases_and_members_have_exact_navigation_spans() {
    let mut host = loader::Host::default();
    host.declarations
        .module(
            "text.open",
            "pub new: Integer -> Integer\npub type Buffer { pub id: Integer }",
        )
        .unwrap();
    host.declarations
        .module("text.history", "pub count: Integer")
        .unwrap();
    let text = "use text.[open as buffer,history]\nbuffer.new 1";
    let analysis = Analysis::new(text, None, &host, &|_| None);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    for (name, module) in [
        ("open", "text.open"),
        ("buffer", "text.open"),
        ("history", "text.history"),
    ] {
        assert_eq!(
            analysis.import_at(text.find(name).unwrap()),
            Some(vec![resolve::Target::Module(resolve::Origin::Host(
                module.into()
            ))])
        );
    }
    let text = "use text.open.[new as create,Buffer as TextBuffer]\ncreate 1";
    let analysis = Analysis::new(text, None, &host, &|_| None);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    for (original, alias) in [("new", "create"), ("Buffer", "TextBuffer")] {
        let targets = analysis.import_at(text.find(original).unwrap()).unwrap();
        assert_eq!(
            analysis.import_at(text.find(alias).unwrap()),
            Some(targets.clone())
        );
        for target in targets {
            let spans =
                fipe_lsp::analysis::import_spans(&analysis.resolved, &target);
            assert!(spans
                .iter()
                .any(|&(start, end)| &text[start..end] == original));
            assert!(!spans
                .iter()
                .any(|&(start, end)| &text[start..end] == alias));
        }
    }
    let partial = "use text.open.[new as create,Buffer as TextBuffer]\ncre";
    let analyse = |text: &str| Analysis::new(text, None, &host, &|_| None);
    let analysis = analyse(partial);
    let offered =
        complete::complete(&analysis, &host, None, partial.len(), &analyse);
    assert!(offered.iter().any(|item| item.label == "create"));
}

#[test]
fn host_public_imports_complete_under_their_exported_names() {
    let mut host = loader::Host::default();
    host.declarations
        .module("original", "pub a: Integer\npub b: Integer")
        .unwrap();
    host.declarations
        .module("facade", "pub use original.[a as renamed,b as hidden]\nhidden = 1\nuse original.b")
        .unwrap();
    let text = "facade.";
    let analyse = |text: &str| Analysis::new(text, None, &host, &|_| None);
    let analysis = analyse(text);
    let offers =
        complete::complete(&analysis, &host, None, text.len(), &analyse);
    assert!(offers.iter().any(|offer| offer.label == "renamed"));
    assert!(!offers.iter().any(|offer| offer.label == "a"
        || offer.label == "b"
        || offer.label == "hidden"));
}

#[test]
fn alias_paths_do_not_load_unrelated_alias_named_files() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-alias-roots");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("original.fipe"), "pub n = 7").unwrap();
    fs::write(dir.join("alias.fipe"), "this is invalid = = =").unwrap();
    let text = "use original as alias\nuse alias.n\nn";
    let host = loader::Host::default();
    let analysis =
        Analysis::new(text, Some(&dir.join("main.fipe")), &host, &|_| None);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_eq!(analysis.files.len(), 1);
    assert_eq!(analysis.files[0].stem, "original");
}

#[test]
fn import_quick_fixes_follow_the_whole_multiline_group() {
    let mut host = loader::Host::default();
    host.sources.push((
        "other".into(),
        Path::new("other.fipe").into(),
        "pub new: Integer -> Integer".into(),
    ));
    host.declarations
        .module("text", "pub trim: String -> String")
        .unwrap();
    host.declarations
        .module("other", "pub new: Integer -> Integer")
        .unwrap();
    let text = "use text.[\ntrim,\n]\nnew 1";
    let analyse = |text: &str| Analysis::new(text, None, &host, &|_| None);
    let analysis = analyse(text);
    let start = text.rfind("new").unwrap();
    let actions = fipe_lsp::actions::code::actions(
        &analysis,
        &host,
        None,
        (start, start + 3),
        &analysis.diagnostics,
        &|source| analyse(source).diagnostics.len(),
    );
    let action = actions
        .iter()
        .find(|action| action.title == "Import `other.new`")
        .unwrap();
    let ((start, end), replacement) = &action.edits[0];
    assert_eq!(*start, text.find("]\n").unwrap() + 2);
    let mut edited = String::from(text);
    edited.replace_range(*start..*end, replacement);
    assert!(analyse(&edited).diagnostics.is_empty());
}

#[test]
fn companion_modules_follow_the_entry_and_each_childs_own_directory() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-companions");
    fs::create_dir_all(dir.join("main/feature/helper")).unwrap();
    fs::write(dir.join("main/feature.fipe"), "pub use self.helper").unwrap();
    fs::write(dir.join("main/feature/helper.fipe"), "pub use self.detail")
        .unwrap();
    fs::write(dir.join("main/feature/helper/detail.fipe"), "pub x = 7")
        .unwrap();
    fs::write(dir.join("feature.fipe"), "this is invalid = = =").unwrap();
    let text = "use self.feature\nfeature.helper.detail.x";
    let host = loader::Host::default();
    let analysis =
        Analysis::new(text, Some(&dir.join("main.fipe")), &host, &|_| None);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_eq!(analysis.files.len(), 3);
    assert!(analysis
        .files
        .iter()
        .any(|file| file.stem == "main.feature.helper.detail"));
    let (_, target) = analysis.target_at(text.rfind('x').unwrap()).unwrap();
    assert_eq!(analysis.definition(&host, &target).len(), 1);
}

#[test]
fn an_explicit_unreadable_child_does_not_fall_back() {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-unreadable-companion");
    fs::create_dir_all(dir.join("main/shadow.fipe")).unwrap();
    fs::write(dir.join("shadow.fipe"), "pub x = 42").unwrap();
    let host = loader::Host::default();
    let analysis = Analysis::new(
        "use self.shadow\nshadow.x",
        Some(&dir.join("main.fipe")),
        &host,
        &|_| None,
    );
    assert!(analysis
        .diagnostics
        .iter()
        .any(|(_, message)| message.contains("cannot read")));
    assert_eq!(analysis.files.len(), 1);
    assert_eq!(analysis.files[0].stem, "main.shadow");
    assert!(analysis.files[0].read_error.is_some());
}

#[test]
fn companion_files_offer_imports_and_reexport_quick_fixes() {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-companion-offers");
    fs::create_dir_all(dir.join("main/module")).unwrap();
    fs::write(
        dir.join("main/module.fipe"),
        "pub use self.helper.[f as thing]",
    )
    .unwrap();
    fs::write(dir.join("main/module/helper.fipe"), "pub f = x => x").unwrap();
    let path = dir.join("main.fipe");
    let host = loader::Host::default();
    let analyse =
        |text: &str| Analysis::new(text, Some(&path), &host, &|_| None);
    let partial = "use self.mo";
    let analysis = analyse(partial);
    let offers = complete::complete(
        &analysis,
        &host,
        Some(&dir),
        partial.len(),
        &analyse,
    );
    assert!(offers.iter().any(|offer| offer.label == "module"));
    assert!(!offers.iter().any(|offer| offer.label == "text"));
    let prefix = "use self.module.";
    let analysis = analyse(prefix);
    let offers = complete::complete(
        &analysis,
        &host,
        Some(&dir),
        prefix.len(),
        &analyse,
    );
    assert!(offers.iter().any(|offer| offer.label == "thing"));
    let imported = "use self.module";
    let analysis = analyse(imported);
    assert!(analysis.import_at(imported.find("self").unwrap()).is_none());
    let targets = analysis
        .import_at(imported.find("module").unwrap())
        .unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(analysis.definition(&host, &targets[0]).len(), 1);

    let text = "thing 1";
    let analysis = analyse(text);
    let actions = fipe_lsp::actions::code::actions(
        &analysis,
        &host,
        Some(&path),
        (0, 5),
        &analysis.diagnostics,
        &|text| analyse(text).diagnostics.len(),
    );
    assert!(actions
        .iter()
        .any(|action| action.title == "Import `self.module.thing`"));
    let prefix = "use self.module\nmodule.";
    let analysis = analyse(prefix);
    let offers = complete::complete(
        &analysis,
        &host,
        Some(&dir),
        prefix.len(),
        &analyse,
    );
    assert!(offers.iter().any(|offer| offer.label == "thing"));
}

#[test]
fn module_documentation_is_not_inherited_by_the_first_declaration() {
    let text = "#!/path/to/fipe-runner\n# License.\n\n## Module only.\npub type P { pub x: Integer }\n\n## Type Q.\npub type Q { pub y: Integer }\n";
    let host = loader::Host::default();
    let analysis = Analysis::new(text, None, &host, &|_| None);
    assert_eq!(analysis.module.doc.as_deref(), Some("Module only."));
    let first = analysis.hover(&host, text.find("P {").unwrap()).unwrap();
    assert!(!first.contains("Module only."), "{first}");
    let second = analysis.hover(&host, text.find("Q {").unwrap()).unwrap();
    assert!(second.contains("Type Q."), "{second}");
}

#[test]
fn signature_parameter_docs_ignore_examples_and_keep_continuations() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-doc-structure");
    fs::create_dir_all(&dir).unwrap();
    let source = "##\n\n## ```fipe\n## - x: Literal example.\n## ```\n## - x: Actual parameter.\n##   More detail.\n## -> Actual result.\npub call: (x: Integer) -> Integer";
    fs::write(dir.join("api.fipe"), source).unwrap();
    let host = loader::host(Some(&dir));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = "use api\napi.call ";
    let analysis = Analysis::new(text, None, &host, &|_| None);
    let help = fipe_lsp::actions::signature::signature_help(
        &analysis,
        &host,
        text.len(),
    )
    .unwrap();
    let docs = help.signatures[0].parameters.as_ref().unwrap()[0]
        .documentation
        .as_ref()
        .unwrap();
    let lsp_types::Documentation::String(docs) = docs else {
        panic!()
    };
    assert_eq!(docs, "- x: Actual parameter.\n  More detail.");
}

#[test]
fn documentation_links_navigate_by_origin_and_keep_alias_rename_identity() {
    use fipe_lsp::{actions::rename, analysis::Source};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-doc-links");
    fs::create_dir_all(&dir).unwrap();
    let api =
        "pub type Box { pub value: I64, hidden: I64 }\npub apply = x => x";
    fs::write(dir.join("api.fipe"), api).unwrap();
    fs::write(dir.join("other.fipe"), "pub type Box { pub value: String }")
        .unwrap();
    let text = "## [`api.Box.value`] [`api.Box.hidden`] [`api.apply`] [`api.Box`]\n\nuse api\nuse other\nuse api.apply as alias\n\n## Uses [`alias`], `alias`, and `` [`alias`] ``.\nf = x => alias x";
    let path = dir.join("main.fipe");
    let host = loader::Host::default();
    let analysis = Analysis::new(text, Some(&path), &host, &|_| None);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let targets = analysis.targets_at(text.find("value`]").unwrap());
    assert_eq!(targets.len(), 1);
    let locations = analysis.definition(&host, &targets[0]);
    assert_eq!(locations.len(), 1);
    let (Source::File(index), span) = &locations[0] else {
        panic!()
    };
    assert_eq!(analysis.files[*index].stem, "api");
    assert_eq!(&api[span.0..span.1], "value");
    assert!(analysis
        .targets_at(text.find("hidden`]").unwrap())
        .is_empty());
    assert_eq!(analysis.targets_at(text.find("apply`]").unwrap()).len(), 1);
    let at = text.find("[`alias`]").unwrap() + 2;
    let (symbol, old) = rename::selected(&analysis, at).unwrap();
    assert!(matches!(symbol, rename::Symbol::Alias(_)));
    assert_eq!(old, "alias");
    let places = analysis.rename_references(&host, &symbol);
    assert_eq!(places.len(), 3, "{places:?}");
    for (source, span) in places {
        assert!(matches!(source, Source::This));
        assert_eq!(&text[span.0..span.1], "alias");
    }
    assert!(rename::mentions("## [`captured`]\nf = x => x", "captured"));
    assert!(!rename::mentions(
        "## ```fipe\n## [`captured`]\n## ```\nf = x => x",
        "captured"
    ));
}

#[test]
fn typed_doc_tails_navigate_exact_fields_without_enabling_field_rename() {
    use fipe_lsp::{actions::rename, analysis::Source};
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-typed-doc-links");
    fs::create_dir_all(&dir).unwrap();
    let api = "pub type Leaf {\n## The actual field.\npub value: I64, hidden: I64\n}\npub type Box<T> { pub child: T }\npub item = Box (Leaf 1 2)";
    fs::write(dir.join("api.fipe"), api).unwrap();
    fs::write(
        dir.join("other.fipe"),
        "pub type Leaf { pub value: String }",
    )
    .unwrap();
    let text = "## Module.\n\nuse api.item as alias\nuse other\n## [`alias.child.value`] [`alias.child.hidden`]\nf = x => x";
    let host = loader::Host::default();
    let analysis =
        Analysis::new(text, Some(&dir.join("main.fipe")), &host, &|_| None);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let offset = text.find("value`]").unwrap();
    let places = analysis.definitions_at(&host, offset);
    let [(Source::File(index), (start, end))] = places.as_slice() else {
        panic!("{places:?}")
    };
    assert_eq!(analysis.files[*index].stem, "api");
    assert_eq!(&api[*start..*end], "value");
    assert!(analysis
        .hover(&host, offset)
        .unwrap()
        .contains("actual field"));
    assert!(rename::selected(&analysis, offset).is_err());
    assert!(analysis
        .definitions_at(&host, text.find("hidden`]").unwrap())
        .is_empty());
    assert_eq!(
        analysis
            .definitions_at(&host, text.find("child.value").unwrap())
            .len(),
        1
    );
    let (symbol, old) =
        rename::selected(&analysis, text.find("alias.child").unwrap()).unwrap();
    assert!(matches!(symbol, rename::Symbol::Alias(_)));
    assert_eq!(old, "alias");
    assert_eq!(analysis.rename_references(&host, &symbol).len(), 3);
}

#[test]
fn import_quick_fixes_preserve_headers_and_documentation_ownership() {
    let mut host = loader::Host::default();
    host.sources.push((
        "other".into(),
        Path::new("other.fipe").into(),
        "pub answer: Integer".into(),
    ));
    host.declarations
        .module("other", "pub answer: Integer")
        .unwrap();
    for header in [
        "",
        "\u{feff}",
        "# License.\n",
        "#!/usr/bin/env -S fipe run\n",
        "\u{feff}#!/usr/bin/env -S fipe run\n# License.\n\n",
    ] {
        for docs in [
            "",
            "## Module.\n",
            "## Module.\n\n",
            "## Module.\n\n## Definition.\n",
        ] {
            for newline in ["\n", "\r\n"] {
                let text = format!("{header}{docs}x = answer\n")
                    .replace('\n', newline);
                let analyse =
                    |text: &str| Analysis::new(text, None, &host, &|_| None);
                let analysis = analyse(&text);
                let start = text.find("answer").unwrap();
                let actions = fipe_lsp::actions::code::actions(
                    &analysis,
                    &host,
                    None,
                    (start, start + 6),
                    &analysis.diagnostics,
                    &|source| analyse(source).diagnostics.len(),
                );
                let action = actions
                    .iter()
                    .find(|action| action.title == "Import `other.answer`")
                    .unwrap();
                let mut edited = text.clone();
                for ((start, end), replacement) in action.edits.iter().rev() {
                    edited.replace_range(*start..*end, replacement);
                }
                assert!(
                    edited.starts_with(&header.replace('\n', newline)),
                    "{edited}"
                );
                assert!(edited.contains(&format!("use other.answer{newline}")));
                if newline == "\r\n" {
                    assert!(!edited.replace("\r\n", "").contains('\n'));
                }
                assert!(analyse(&edited).diagnostics.is_empty(), "{edited}");
                let module = parse::parse(lex::lex(&edited)).unwrap();
                assert_eq!(
                    module.doc.as_deref(),
                    analysis.module.doc.as_deref()
                );
                assert_eq!(
                    module.documentation_at(edited.find("x =").unwrap()),
                    analysis.module.documentation_at(text.find("x =").unwrap())
                );
                if header.starts_with("#!") {
                    assert!(edited.starts_with("#!/usr/bin/env -S fipe run"));
                }
            }
        }
    }
}

#[test]
fn header_parameter_help_and_hover_keep_rich_bodies() {
    let host = loader::host(None);
    for header in [
        "## - x: **First** [`helper`].\n##   \\ ```text\n##   \\ - literal: body\n##   \\ ```\nf = x y => x + y",
        "f =\n## - x: **First** [`helper`].\n## ```text\n## - literal: body\n## ```\n## - y: second\nx y => x + y",
        "f =\n## **First** [`helper`].\n## ```text\n## \\- literal: body\n## ```\n## | second\nx y => x + y",
        "f = x ## **First** [`helper`].\n## ```text\n## - literal: body\n## ```\ny ## second\n=> x + y",
    ] {
        let text = format!("## module\n\nhelper = 1\n{header}\nf ");
        let analysis = Analysis::new(&text, None, &host, &|_| None);
        let help = fipe_lsp::actions::signature::signature_help(&analysis, &host, text.len()).unwrap();
        let docs = help.signatures[0].parameters.as_ref().unwrap()[0].documentation.as_ref().unwrap();
        let lsp_types::Documentation::String(docs) = docs else { panic!() };
        assert!(docs.contains("**First** [`helper`]."), "{docs}");
        assert!(docs.contains("```text\n  - literal: body\n  ```"), "{docs}");
        assert!(!docs.contains("second"), "{docs}");
        assert_eq!(analysis.resolved.documentation_links.len(), 1);
        let definition = analysis.hover(&host, text.find("f =").unwrap()).unwrap();
        assert!(definition.contains("**First**"), "{definition}");
    }
}

#[test]
fn direct_api_labels_do_not_detach_header_or_canonical_parameter_help() {
    let directory =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-parameter-api-labels");
    fs::create_dir_all(&directory).unwrap();
    for header in [
        "## - api: canonical\nf: (api: I64) -> I64 = impl_arg => impl_arg",
        "f: (api: I64) -> I64 =\n## - impl_arg: named\nimpl_arg => impl_arg",
        "f: (api: I64) -> I64 =\n## unnamed\nimpl_arg => impl_arg",
        "f: (api: I64) -> I64 = impl_arg ## beside\n=> impl_arg",
    ] {
        let source = format!("## module\n\n{}", header.replace("f:", "pub f:"));
        fs::write(directory.join("labels.fipe"), source).unwrap();
        let host = loader::host(Some(&directory));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let text = String::from("use labels\nlabels.f ");
        let analysis = Analysis::new(&text, None, &host, &|_| None);
        let help = fipe_lsp::actions::signature::signature_help(
            &analysis,
            &host,
            text.len(),
        )
        .unwrap();
        assert!(
            help.signatures[0].parameters.as_ref().unwrap()[0]
                .documentation
                .is_some(),
            "{header}"
        );
        assert!(
            !analysis
                .diagnostics
                .iter()
                .any(|(_, message)| message.contains("documentation")),
            "{:?}",
            analysis.diagnostics
        );
    }
}
