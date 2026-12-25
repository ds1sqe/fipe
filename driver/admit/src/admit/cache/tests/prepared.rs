//! Entries of scripts checked over a prepared library.

use super::*;
use crate::admit::Scripts;
use crate::library::{self, Binding, Prepared, Source};

const ALL: library::Limits = library::Limits {
    modules: usize::MAX,
    source_bytes: usize::MAX,
};

fn source<'a>(
    name: &'a str,
    text: &'a str,
    dependencies: &'a [&'a str],
) -> Source<'a> {
    Source {
        name,
        text,
        dependencies,
    }
}

/// Everything a check over a prepared library takes.
#[derive(Clone)]
struct Input {
    source: &'static str,
    home: &'static str,
    files: Vec<(String, String)>,
    prepared: Prepared,
    options: crate::check::Options,
    limits: Limits,
}

impl Input {
    /// What a caller observes of the check, with `store` or without one.
    fn check(&self, store: Option<&Memory>) -> String {
        let (home, files) = (self.home, self.files.clone());
        let limits = ProducerLimits::default();
        let report = match store {
            None => Executable::check_prepared_script(
                self.source,
                home,
                files,
                &self.prepared,
                self.options,
                self.limits,
                limits,
            ),
            Some(store) => Executable::check_prepared_script_cached(
                self.source,
                home,
                files,
                &self.prepared,
                self.options,
                self.limits,
                limits,
                store,
            ),
        };
        summary(self.prepared.declarations(), &report)
    }

    fn names(&self) -> [String; 3] {
        let keys = Keys::prepared(
            &self.prepared,
            &self.files,
            self.source,
            self.home,
            self.options,
            self.limits,
        );
        [Kind::Producer, Kind::Context, Kind::Script]
            .map(|kind| keys.name(kind))
    }
}

/// `io` as the host declares it, a library with one binding, `lib.n` as
/// given.
fn prepared(io: &str, n: &str) -> Prepared {
    let mut declarations = Declarations::new();
    declarations.module("io", io).unwrap();
    library::prepare_bound(
        &[
            source("lib", n, &[]),
            source("user", "use leaf\npub m = leaf.n + 1", &["lib"]),
        ],
        &["user"],
        &declarations,
        ALL,
        &[Binding {
            owner: "user",
            local: "leaf",
            target: "lib",
        }],
    )
    .unwrap()
}

const IO: &str = "pub type resource File\npub read: () -> Integer";

fn input() -> Input {
    Input {
        source: "use user\nuse helper\nuser.m + helper.k",
        home: "main",
        files: vec![("helper".into(), "pub k = 10".into())],
        prepared: prepared(IO, "pub n = 1"),
        options: crate::check::Options::default(),
        limits: Limits::default(),
    }
}

/// `input` with one thing changed. The first two give another value, the
/// third does not check.
fn others() -> Vec<(&'static str, Input)> {
    let base = input();
    let strict = crate::check::Options {
        strict: true,
        ..base.options
    };
    let limits = Limits {
        nodes: base.limits.nodes - 1,
        ..base.limits
    };
    let changed = |change: &dyn Fn(&mut Input)| {
        let mut input = base.clone();
        change(&mut input);
        input
    };
    vec![
        (
            "library source",
            changed(&|i| i.prepared = prepared(IO, "pub n = 2")),
        ),
        ("file", changed(&|i| i.files[0].1 = "pub k = 20".into())),
        (
            "file that does not check",
            changed(&|i| i.files[0].1 = "pub k = \"a\"".into()),
        ),
        ("script", changed(&|i| i.source = "use user\nuser.m")),
        ("home", changed(&|i| i.home = "other")),
        ("options", changed(&|i| i.options = strict)),
        ("limits", changed(&|i| i.limits = limits)),
        (
            "host declarations",
            changed(&|i| {
                i.prepared = prepared(
                    "pub type resource File\npub read: () -> String",
                    "pub n = 1",
                );
            }),
        ),
    ]
}

#[test]
fn a_changed_input_is_checked_again_and_an_equal_one_puts_nothing() {
    let base = input();
    let expected = base.check(None);
    let store = Memory::default();
    assert_eq!(base.check(Some(&store)), expected);
    assert_eq!(store.puts.get(), 3);
    assert_eq!(base.check(Some(&store)), expected);
    assert_eq!(store.puts.get(), 3, "a hit puts nothing");
    for (label, other) in others() {
        let expected = other.check(None);
        let puts = store.puts.get();
        assert_eq!(other.check(Some(&store)), expected, "{label}");
        assert!(store.puts.get() > puts, "{label}: checked again");
        assert_eq!(other.check(Some(&store)), expected, "{label} again");
    }
    let puts = store.puts.get();
    assert_eq!(base.check(Some(&store)), expected);
    assert_eq!(store.puts.get(), puts, "the first entries are still there");
}

/// Each entry cut, changed, emptied, and replaced by the entry of the same
/// kind of another check.
#[test]
fn an_entry_that_does_not_fit_gives_the_result_of_a_fresh_check() {
    let base = input();
    let expected = base.check(None);
    let store = Memory::default();
    base.check(Some(&store));
    let good = store.snapshot();
    let names = base.names();
    let mut bad: Vec<(String, usize, Vec<u8>)> = Vec::new();
    for (kind, name) in names.iter().enumerate() {
        let bytes = &good[name];
        let mut flipped = bytes.clone();
        flipped[bytes.len() / 2] ^= 1;
        bad.push(("cut".into(), kind, bytes[..bytes.len() - 1].to_vec()));
        bad.push(("changed".into(), kind, flipped));
        bad.push(("empty".into(), kind, Vec::new()));
        bad.push((
            "next kind".into(),
            kind,
            good[&names[(kind + 1) % 3]].clone(),
        ));
    }
    for (label, other) in others() {
        let theirs = Memory::default();
        other.check(Some(&theirs));
        for (kind, name) in other.names().iter().enumerate() {
            // An equal name is an equal entry; a failed check puts one.
            if *name != names[kind] {
                if let Some(bytes) = theirs.get(name) {
                    bad.push((format!("of another {label}"), kind, bytes));
                }
            }
        }
    }
    for (label, kind, bytes) in bad {
        store.put(&names[kind], &bytes);
        assert_eq!(base.check(Some(&store)), expected, "{label}, entry {kind}");
        assert!(store.snapshot() == good, "{label}: entries put again");
    }
}

/// The key of a prepared library is that of the sources, roots and
/// bindings it came from, so both cached checks share their entries.
#[test]
fn a_prepared_library_uses_the_entries_of_its_sources() {
    let declarations = Declarations::new();
    let text = "use std.path\npath.parse \"a/b\"";
    let (options, limits) =
        (crate::check::Options::default(), ProducerLimits::default());
    let prepared = library::prepare_bound(
        library::SOURCES,
        &["std"],
        &declarations,
        ALL,
        &[],
    )
    .unwrap();
    // In the order of the preparation, as an executable carries them.
    let dependencies: Vec<Vec<&str>> = prepared
        .sources()
        .map(|(name, _)| prepared.dependencies(name).unwrap().collect())
        .collect();
    let sources: Vec<Source<'_>> = prepared
        .sources()
        .zip(&dependencies)
        .map(|((name, text), dependencies)| source(name, text, dependencies))
        .collect();
    let store = Memory::default();
    let bound = || {
        let report = Executable::check_bound_script_cached(
            text,
            "main",
            vec![],
            &sources,
            &["std"],
            &[],
            &declarations,
            options,
            Limits::default(),
            limits,
            &store,
        );
        summary(&declarations, &report)
    };
    let shared = Input {
        source: text,
        home: "main",
        files: vec![],
        prepared: prepared.clone(),
        options,
        limits: Limits::default(),
    };
    let expected = bound();
    let entries = store.snapshot();
    assert_eq!(shared.check(Some(&store)), expected);
    assert_eq!(store.puts.get(), 3, "read, not put again");
    store.entries.borrow_mut().clear();
    assert_eq!(shared.check(Some(&store)), expected);
    assert!(store.snapshot() == entries, "the same bytes");
    assert_eq!(bound(), expected);
    assert_eq!(store.puts.get(), 6);
}

#[test]
fn the_roots_found_select_the_same_sources() {
    let library = [
        source("a", "", &[]),
        source("b", "use a", &["a"]),
        source("c", "", &[]),
        source("d", "use c\nuse b", &["c", "b"]),
        source("e", "use a\nuse c\nuse b", &["a", "c", "b"]),
    ];
    // The order is that of the preparation, except in the last case.
    for (given, order, found) in [
        (&["d"][..], &["c", "a", "b", "d"][..], &["d"][..]),
        (&["b", "d"], &["a", "b", "c", "d"], &["b", "d"]),
        (&["a", "c", "b"], &["a", "c", "b"], &["a", "c", "b"]),
        (&["c", "b"], &["c", "a", "b"], &["c", "b"]),
        (&["a", "d", "b"], &["a", "c", "b", "d"], &["a", "d"]),
        (&["c", "b", "e"], &["c", "a", "b", "e"], &["e"]),
    ] {
        let order_of = |roots: &[&str]| {
            library::prepare_bound(
                &library,
                roots,
                &Declarations::new(),
                ALL,
                &[],
            )
            .unwrap()
            .sources()
            .map(|(name, _)| String::from(name))
            .collect::<Vec<_>>()
        };
        assert_eq!(order_of(given), order, "{given:?}");
        let selected: Vec<_> = order
            .iter()
            .map(|name| *library.iter().find(|s| s.name == *name).unwrap())
            .collect();
        let roots = crate::admit::cache::roots(&selected);
        assert_eq!(roots, found, "{given:?}");
        let again: &[&str] = match found {
            ["e"] => &["a", "c", "b", "e"],
            _ => order,
        };
        assert_eq!(order_of(&roots), again, "{given:?}");
    }
}

/// A row that its owner does not use, to a source that nothing selected.
/// The preparation keeps the row; the same check from the kept sources and
/// rows refuses it, with entries of the prepared library in the store too.
#[test]
fn a_row_to_a_source_not_selected_does_not_share_entries() {
    let kept = [source("a", "pub n = 1", &[])];
    let rows = [Binding {
        owner: "a",
        local: "leaf",
        target: "z",
    }];
    let declarations = Declarations::new();
    let prepared = library::prepare_bound(
        &[kept[0], source("z", "pub n = 2", &[])],
        &["a"],
        &declarations,
        ALL,
        &rows,
    )
    .unwrap();
    assert_eq!(prepared.sources().count(), 1);
    assert_eq!(prepared.bindings().count(), 1);
    let input = Input {
        source: "use a\na.n",
        prepared,
        files: vec![],
        ..input()
    };
    let store = Rc::new(Memory::default());
    let expected = input.check(None);
    assert_eq!(input.check(Some(&store)), expected);
    assert_eq!(store.puts.get(), 3);
    // `Scripts` over the library uses the same entries.
    let scripts = Scripts::with_prepared_store(
        input.prepared.clone(),
        input.limits,
        ProducerLimits::default(),
        Rc::clone(&store) as Rc<dyn Store>,
    )
    .unwrap();
    let report = scripts.check(input.source, input.home, vec![], input.options);
    assert_eq!(summary(&declarations, &report), expected);
    assert_eq!(store.puts.get(), 3, "read");
    let refused = Executable::check_bound_script_cached(
        input.source,
        input.home,
        vec![],
        &kept,
        &["a"],
        &rows,
        &declarations,
        input.options,
        input.limits,
        ProducerLimits::default(),
        &*store,
    );
    assert!(
        matches!(refused, Err(PrepareError::InvalidSource { .. })),
        "{}",
        summary(&declarations, &refused)
    );
    assert_eq!(input.check(Some(&store)), expected);
    assert_eq!(store.puts.get(), 3, "read");
}
