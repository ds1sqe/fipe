use super::cards::cards;
use super::exports::declared_exports;
use super::render::fence;
use super::*;
use fipe_semantic::{decl::Declarations, infer, resolve};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().join(format!(
            "fipe-doc-verifier-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn verifier_reads_actual_files_and_refuses_missing_duplicate_or_escaping_targets(
) {
    let scratch = Scratch::new();
    let destination = Destination {
        page: "page.md".into(),
        anchor: "public".into(),
    };
    assert!(
        verify_written(&scratch.0, std::slice::from_ref(&destination)).is_err()
    );
    let path = scratch.0.join("page.md");
    fs::write(&path, "no anchor").unwrap();
    assert!(
        verify_written(&scratch.0, std::slice::from_ref(&destination)).is_err()
    );
    fs::write(&path, "<a id=\"public\"></a>\n").unwrap();
    assert!(
        verify_written(&scratch.0, std::slice::from_ref(&destination)).is_ok()
    );
    fs::write(&path, "<a id=\"public\"></a>\n<a id=\"public\"></a>").unwrap();
    assert!(verify_written(&scratch.0, &[destination]).is_err());
    for page in [
        "../page.md",
        "/page.md",
        "sub/page.md",
        "x%2fy.md",
        "x?y.md",
    ] {
        assert!(verify_written(
            &scratch.0,
            &[Destination {
                page: page.into(),
                anchor: "public".into()
            }]
        )
        .is_err());
    }
}

#[test]
fn registry_requires_unique_anchors_and_keeps_ambiguous_providers_unlinked() {
    let mut registry = Registry::default();
    let first = Destination {
        page: "index.md".into(),
        anchor: "one".into(),
    };
    let second = Destination {
        page: "index.md".into(),
        anchor: "two".into(),
    };
    assert!(registry.insert_anchor(&first).is_ok());
    assert!(registry.insert_anchor(&first).is_err());
    let key = Target::TypeMember {
        ty: Box::new(Target::Type {
            origin: Origin::Prelude,
            name: "T".into(),
        }),
        member: "get".into(),
    };
    unique(&mut registry.targets, key.clone(), first);
    unique(&mut registry.targets, key.clone(), second);
    assert!(registry.target(&key, &Origin::This).is_none());
}

#[test]
fn declared_self_and_typed_fields_use_their_actual_host_home() {
    let text = "## Module [`item`].\n\n## Type [`Self`] [`Self.value`] [`Self.hidden`].\npub type Box { pub value: I64, hidden: I64 }\n## Value [`item.value`] [`item.hidden`].\npub item: Box\n";
    let mut declarations = Declarations::new();
    declarations.module("api", text).unwrap();
    let namespace = declarations.get_module("api").unwrap();
    let home = Origin::Host("api".into());
    let (resolved, _) = resolve::resolve_declared_source(
        &namespace.module,
        &declarations,
        &home,
    );
    let exports = declared_exports(namespace, &home);
    let mut source = Source {
        home: home.clone(),
        label: "Supplied api".into(),
        page: "host-617069.md".into(),
        text: text.into(),
        module: namespace.module.clone(),
        resolved,
        typed: infer::infer_declared_documentation(&declarations, &home),
        cards: Vec::new(),
    };
    source.cards = cards(&source, &exports);
    let mut registry = Registry::default();
    registry.register(&source).unwrap();
    register_parameters(&source, &mut registry).unwrap();
    let mut emitted = Vec::new();
    let sources = [source];
    let page = render(&sources[0], &sources, &registry, &mut emitted);
    assert!(page.contains("[`Self`](host-617069.md#type-426f78)"));
    for target in ["Self.value", "item.value"] {
        assert!(page.contains(&format!(
            "[`{target}`](host-617069.md#field-426f78-76616c7565)"
        )));
    }
    assert!(page.contains("[`Self.hidden`]"));
    assert!(page.contains("[`item.hidden`]"));
    assert!(!page.contains("## field `Box.hidden`"));
    let scratch = Scratch::new();
    write_pages(
        &scratch.0.join("output"),
        &BTreeMap::from([("host-617069.md".into(), page)]),
        &emitted,
    )
    .unwrap();
}

#[test]
fn generated_fences_outgrow_backtick_runs_and_page_writes_never_truncate() {
    assert_eq!(
        fence("value: `a````b`"),
        "`````fipe\nvalue: `a````b`\n`````\n\n"
    );
    let scratch = Scratch::new();
    let path = scratch.0.join("page.md");
    fs::write(&path, "sentinel").unwrap();
    assert!(write_page(&path, "replacement").is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "sentinel");
}

#[test]
fn file_source_reports_each_resolution_error_in_its_own_text() {
    let scratch = Scratch::new();
    let root = scratch.0.join("entry.fipe");
    fs::write(&root, "use child\nx = missing\ny = absent\n").unwrap();
    fs::write(
        scratch.0.join("child.fipe"),
        "# é\n\nx = missing\ny = absent\n",
    )
    .unwrap();
    let graph = Graph::read(&root).unwrap();
    let declarations = SourceProfile::Legacy.declarations();
    for (index, (file, module)) in std::iter::once(graph.entry())
        .chain(graph.files())
        .enumerate()
    {
        let (status, message) = file_source(
            file,
            module,
            index == 0,
            &declarations,
            graph.modules(),
        )
        .err()
        .unwrap();
        assert_eq!(status, 1);
        let path = display_path(file.path());
        let first = index + 2;
        let last = first + 1;
        let detail = "error[RES003] resolve.unknown-name: unknown name";
        assert_eq!(
            message,
            format!("{path}:{first}:5: {detail}\n{path}:{last}:5: {detail}")
        );
    }
}

#[test]
fn generation_and_verification_name_each_page_problem() {
    let scratch = Scratch::new();
    let name = "book.md";
    let destination = Destination {
        page: name.into(),
        anchor: "module".into(),
    };
    let verify = || {
        verify_written(&scratch.0, std::slice::from_ref(&destination))
            .unwrap_err()
    };
    assert!(verify().contains("error[CLI030] cli.doc-read: "));
    let path = scratch.0.join(name);
    fs::create_dir(&path).unwrap();
    assert!(verify().contains("error[CLI031] cli.doc-page: "));
    fs::remove_dir(&path).unwrap();
    fs::write(&path, [0xff]).unwrap();
    assert!(verify().contains("error[CLI030] cli.doc-read: "));
    fs::write(&path, "No anchor").unwrap();
    assert!(
        verify().starts_with("book.md#module: error[CLI032] cli.doc-anchor: ")
    );

    let directory = scratch.0.join("new");
    let pages = BTreeMap::from([("a\nb.md".into(), String::new())]);
    assert_eq!(
        write_pages(&directory, &pages, &[]).unwrap_err(),
        r"error[CLI033] cli.doc.defect: invalid page component a\nb.md"
    );
    assert!(!directory.exists());
    let detail = io::Error::other("line\nnext\trest");
    let message =
        page_error(Path::new("a b\ncafé.md"), &cli::DOC_WRITE, &detail);
    assert_eq!(
        message,
        r"a b\ncafé.md: error[CLI029] cli.doc-write: line\nnext\trest"
    );
    assert_eq!(detail.to_string(), "line\nnext\trest");
}
