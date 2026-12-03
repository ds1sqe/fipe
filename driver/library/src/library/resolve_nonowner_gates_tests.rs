use crate::library::{self, Limits, Source};
use crate::{
    decl::Declarations,
    resolve::{
        resolve_in_sources, resolve_partial, sources::Binding, Resolver,
    },
};
use alloc::{string::String, vec::Vec};

#[test]
fn owner_rows_keep_raw_reach_and_initializer_edges() {
    let declarations = Declarations::new();
    let prepared = library::prepare_bound(
        &[
            Source {
                name: "client",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "l1",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "target",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["client", "l1"],
        &declarations,
        Limits {
            modules: 8,
            source_bytes: 1024,
        },
        &[
            Binding {
                owner: "client",
                local: "zq",
                target: "target",
            },
            Binding {
                owner: "l1",
                local: "zq",
                target: "target",
            },
        ],
    )
    .unwrap();
    let files: Vec<_> = [
        ("client", "use map.value"),
        ("map", "pub value = 9"),
        ("l1", "use l0.hop as h\nuse h.value as v\npub x = v"),
        ("l0", "pub use real as hop"),
        ("real", "pub value = 1"),
    ]
    .into_iter()
    .map(|(name, text)| {
        (
            String::from(name),
            crate::parse::parse(crate::lex::lex(text)).unwrap(),
        )
    })
    .collect();
    let sources =
        crate::resolve::sources::SourceContext::new(&files, Some(&prepared));
    let mut resolver = Resolver::new(&files[0].1, &declarations, &files);
    resolver.sources = sources;
    assert_eq!(resolver.used(&files[0].1, "client"), ["map"]);
    assert_eq!(resolver.used(&files[2].1, "l1"), ["l0", "l0"]);
    let entry = crate::parse::parse(crate::lex::lex("use client")).unwrap();
    let (entry_resolution, _) = resolve_partial(&entry, &declarations, &files);
    assert_eq!(
        crate::lowering::file_order(&entry_resolution, &declarations, sources),
        ["map", "client"]
    );
}

#[test]
fn unrelated_rows_keep_raw_reexport_replay() {
    let declarations = Declarations::new();
    let prepared = library::prepare_bound(
        &[
            Source {
                name: "authority",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "target",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["authority"],
        &declarations,
        Limits {
            modules: 8,
            source_bytes: 1024,
        },
        &[Binding {
            owner: "authority",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let files: Vec<_> = [
        ("a", "use b.value as c\npub use c.value"),
        ("b", "pub value = 2"),
        ("c", "pub value = 99"),
    ]
    .into_iter()
    .map(|(name, text)| {
        (
            String::from(name),
            crate::parse::parse(crate::lex::lex(text)).unwrap(),
        )
    })
    .collect();
    let entry =
        crate::parse::parse(crate::lex::lex("use a.value\nvalue")).unwrap();
    let raw = resolve_partial(&entry, &declarations, &files);
    let bound = resolve_in_sources(
        &entry,
        &declarations,
        crate::resolve::sources::SourceContext::new(&files, Some(&prepared)),
        None,
        None,
    );
    assert_eq!(alloc::format!("{bound:?}"), alloc::format!("{raw:?}"));
}

#[test]
fn unrelated_rows_keep_raw_reach_and_initializer_edges() {
    let declarations = Declarations::new();
    let prepared = library::prepare_bound(
        &[
            Source {
                name: "authority",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "target",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["authority"],
        &declarations,
        Limits {
            modules: 8,
            source_bytes: 1024,
        },
        &[Binding {
            owner: "authority",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let files: Vec<_> = [
        ("client", "use map.value"),
        ("map", "pub value = 9"),
        ("l1", "use l0.hop as h\nuse h.value as v\npub x = v"),
        ("l0", "pub use real as hop"),
        ("real", "pub value = 1"),
    ]
    .into_iter()
    .map(|(name, text)| {
        (
            String::from(name),
            crate::parse::parse(crate::lex::lex(text)).unwrap(),
        )
    })
    .collect();
    let sources =
        crate::resolve::sources::SourceContext::new(&files, Some(&prepared));
    let mut resolver = Resolver::new(&files[0].1, &declarations, &files);
    resolver.sources = sources;
    // The importing resolver owns a row, but the visited module does not.
    resolver.own = Some("authority");
    assert_eq!(resolver.used(&files[0].1, "client"), ["map"]);
    assert_eq!(resolver.used(&files[2].1, "l1"), ["l0", "l0"]);
    let entry = crate::parse::parse(crate::lex::lex("use client")).unwrap();
    let (entry_resolution, _) = resolve_partial(&entry, &declarations, &files);
    assert_eq!(
        crate::lowering::file_order(&entry_resolution, &declarations, sources),
        ["map", "client"]
    );
}
