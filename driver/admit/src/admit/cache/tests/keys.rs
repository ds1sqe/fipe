//! Declaration and bound script cache entries and their library keys.

use super::*;

#[test]
fn interface_entries_hit_and_refuse_corruption() {
    let declarations = resource_declarations();
    let files = vec![(
        String::from("geo"),
        crate::parse::parse(crate::lex::lex("pub double: Integer -> Integer"))
            .unwrap(),
    )];
    let plain =
        CheckedDeclarations::check(&declarations, &files, Limits::default())
            .unwrap();
    let store = Memory::default();
    let check = || {
        crate::admit::check_cached(
            &declarations,
            &files,
            Limits::default(),
            &store,
        )
        .unwrap()
    };
    // Compare the stored form. Decoded declarations omit documentation and
    // comments that the checker never reads.
    let narrowed = |checked_declarations: CheckedDeclarations| {
        encode(&Rc::new(checked_declarations), &Side::default(), None)
            .unwrap()
            .0
    };
    let expected = narrowed(plain);
    let cold = check();
    assert_eq!(store.puts.get(), 1);
    let hit = check();
    assert_eq!(store.puts.get(), 1, "a hit puts nothing");
    assert_eq!(hit.members().len(), cold.members().len());
    assert!(narrowed(cold) == expected, "cold differs");
    assert!(narrowed(hit) == expected, "hit differs");
    let key =
        CheckedDeclarationsKey::new(&declarations, &files, Limits::default());
    let good = store.snapshot();
    store.edit(&key.name(), |bytes| {
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
    });
    assert_eq!(key.load(&store).err(), Some(Miss::Checksum));
    assert!(narrowed(check()) == expected, "fallback differs");
    assert!(store.snapshot() == good, "entry rewritten");
    // Another file tree, documentation included, is another entry.
    let documented = vec![(
        String::from("geo"),
        crate::parse::parse(crate::lex::lex(
            "## Doubles.\npub double: Integer -> Integer",
        ))
        .unwrap(),
    )];
    assert_ne!(
        CheckedDeclarationsKey::new(
            &declarations,
            &documented,
            Limits::default()
        )
        .name(),
        key.name()
    );
}

#[test]
fn declarations_that_differ_only_in_a_comment_have_different_keys() {
    let keyed = |text| {
        let mut declarations = Declarations::new();
        declarations.module("io", text).unwrap();
        CheckedDeclarationsKey::new(&declarations, &[], Limits::default())
            .name()
    };
    // The comments have one length, so every span of the later text is
    // the same and only the kept text tells the two apart.
    let first = keyed("# aaa\npub f: Integer -> Integer");
    assert_eq!(first, keyed("# aaa\npub f: Integer -> Integer"));
    assert_ne!(first, keyed("# bbb\npub f: Integer -> Integer"));
}

#[test]
fn bound_scripts_hit_as_prepared_checks_do_and_key_their_library() {
    use crate::library;
    let declarations = Declarations::new();
    let source = "use std.path\nuse helper\n\
        path.parse helper.text | { Ok p => path.components p, Err _ => [] }";
    let files =
        vec![(String::from("helper"), String::from("pub text = \"a/b\""))];
    let roots = ["std"];
    let (options, limits) =
        (crate::check::Options::default(), ProducerLimits::default());
    let all = library::Limits {
        modules: library::SOURCES.len(),
        source_bytes: usize::MAX,
    };
    let prepared = library::prepare_bound(
        library::SOURCES,
        &roots,
        &declarations,
        all,
        &[],
    )
    .unwrap();
    let plain = Executable::check_prepared_script(
        source,
        "main",
        files.clone(),
        &prepared,
        options,
        Limits::default(),
        limits,
    );
    let expected = summary(&declarations, &plain);
    assert!(plain.unwrap().executable().is_some());
    let bound = |files: Vec<(String, String)>, roots: &[&str], store| {
        Executable::check_bound_script_cached(
            source,
            "main",
            files,
            library::SOURCES,
            roots,
            &[],
            &declarations,
            options,
            Limits::default(),
            limits,
            store,
        )
    };
    let store = Memory::default();
    let cold = bound(files.clone(), &roots, &store);
    assert_eq!(summary(&declarations, &cold), expected, "cold");
    assert_eq!(store.puts.get(), 3, "three entries");
    let hit = bound(files.clone(), &roots, &store);
    assert_eq!(store.puts.get(), 3, "a hit puts nothing");
    assert_eq!(summary(&declarations, &hit), expected, "hit");
    // A library that does not prepare, and a file named as a library
    // source, are refused as `check_prepared_script` refuses the file.
    let refused = Some(PrepareError::InvalidSource {
        site: crate::token::Span::default(),
    });
    let store = Memory::default();
    assert_eq!(bound(files, &["missing"], &store).err(), refused);
    let stem = vec![(String::from("std.path"), String::from("pub x = 1"))];
    assert_eq!(bound(stem, &roots, &store).err(), refused);
    assert_eq!(store.puts.get(), 0);
}

/// Every library input is in the context and script keys only; a bound
/// key shares its producer, never its context, with an unbound one.
#[test]
fn bound_keys_take_every_library_input() {
    use crate::library::{self, Binding, Source};
    let declarations = Declarations::new();
    let source = "use std.path\n1";
    let files = vec![(String::from("helper"), String::from("pub x = 1"))];
    let roots = ["std"];
    let options = crate::check::Options::default();
    let names =
        |sources: &[Source<'_>], roots: &[&str], rows: &[Binding<'_>]| {
            let keys = Keys::bound(
                &declarations,
                (sources, roots, rows),
                &files,
                source,
                "main",
                options,
                Limits::default(),
            );
            [Kind::Producer, Kind::Context, Kind::Script]
                .map(|kind| keys.name(kind))
        };
    let reference = names(library::SOURCES, &roots, &[]);
    let unbound = Keys::script(
        &declarations,
        &files,
        source,
        "main",
        options,
        Limits::default(),
    );
    assert_eq!(unbound.name(Kind::Producer), reference[0]);
    assert_ne!(unbound.name(Kind::Context), reference[1]);
    let edited = format!("{} ", library::SOURCES[1].text);
    let mut text = library::SOURCES.to_vec();
    text[1].text = &edited;
    let mut dependency = library::SOURCES.to_vec();
    dependency[0].dependencies = &["std.path"];
    let mut order = library::SOURCES.to_vec();
    order.swap(1, 2);
    let row = [Binding {
        owner: "std",
        local: "p",
        target: "std.path",
    }];
    for (label, changed) in [
        ("text", names(&text, &roots, &[])),
        ("dependencies", names(&dependency, &roots, &[])),
        ("order", names(&order, &roots, &[])),
        ("roots", names(library::SOURCES, &["std.path"], &[])),
        ("bindings", names(library::SOURCES, &roots, &row)),
    ] {
        assert_eq!(changed[0], reference[0], "{label}: producer");
        assert_ne!(changed[1], reference[1], "{label}: context");
        assert_ne!(changed[2], reference[2], "{label}: script");
    }
}
