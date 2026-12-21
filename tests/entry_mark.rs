//! The entry is told by the mark in the tables, never by the label `main`.
use fipe::{
    check,
    decl::Declarations,
    hir::Tables,
    lex::lex,
    parse::parse,
    value::{structural, Prelude, Reason},
};

/// Lowers `source` over a host module and files, as a Rust caller does.
fn tables_of(
    host: &[(&str, &str)],
    files: &[(&str, &str)],
    source: &str,
) -> Tables {
    let mut declarations = Declarations::new();
    for (name, text) in host {
        declarations.module(name, text).unwrap();
    }
    let files: Vec<(String, _)> = files
        .iter()
        .map(|(name, text)| ((*name).to_string(), parse(lex(text)).unwrap()))
        .collect();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &files, check::Options::default())
            .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    let program = check::program(&unit);
    let tables = program.tables.borrow().clone();
    tables
}

/// The meaning of `Point` in the entry and in the other module.
fn points(tables: &Tables) -> (usize, usize) {
    let found: Vec<(usize, bool)> = tables
        .meanings
        .iter()
        .enumerate()
        .filter(|(_, meaning)| meaning.label == "Point")
        .map(|(index, meaning)| {
            (index, tables.is_entry_namespace(meaning.namespace))
        })
        .collect();
    assert_eq!(found.len(), 2, "{found:?}");
    let entry = found.iter().find(|(_, entry)| *entry).unwrap().0;
    let other = found.iter().find(|(_, entry)| !*entry).unwrap().0;
    (entry, other)
}

/// What a caller sees when no default exists for `from -> to`.
fn refusal(tables: &Tables, from: usize, to: usize) -> String {
    let ty = fipe::hir::Type::Function {
        parameter: Box::new(fipe::hir::Type::Meaning {
            index: from,
            arguments: vec![],
        }),
        result: Box::new(fipe::hir::Type::Meaning {
            index: to,
            arguments: vec![],
        }),
    };
    match structural::default(&ty, tables, &Prelude::new(tables)) {
        Err(Reason::Message(message)) => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_host_module_named_main_is_not_the_entry() {
    let tables = tables_of(
        &[("main", "pub type Point\npub make: Point")],
        &[],
        "use main\ntype Point { a: Integer }\nf: main.Point -> Point = x => Point { a: 1 }\nf",
    );
    let (entry, host) = points(&tables);
    assert_eq!(tables.namespaces[tables.meanings[entry].namespace], "main");
    assert_eq!(tables.namespaces[tables.meanings[host].namespace], "main");
    assert!(!tables.is_file_namespace(tables.meanings[host].namespace));
    assert_eq!(
        refusal(&tables, host, entry),
        "no default for the type main.Point -> Point"
    );
    assert_eq!(
        refusal(&tables, entry, host),
        "no default for the type Point -> main.Point"
    );
}

#[test]
fn a_file_module_named_main_is_not_the_entry() {
    let tables = tables_of(
        &[],
        &[("main", "pub type Point { b: Integer }")],
        "use main\ntype Point { a: Integer }\nf: main.Point -> Point = x => Point { a: 1 }\nf",
    );
    let (entry, file) = points(&tables);
    assert!(tables.is_file_namespace(tables.meanings[file].namespace));
    assert_eq!(
        refusal(&tables, file, entry),
        "no default for the type main.Point -> Point"
    );
    assert_eq!(
        refusal(&tables, entry, file),
        "no default for the type Point -> main.Point"
    );
}

#[test]
fn an_entry_beside_another_module_has_no_module_in_its_words() {
    let tables = tables_of(
        &[("seed", "pub type Point\npub make: Point")],
        &[],
        "use seed\ntype Point { a: Integer }\nf: seed.Point -> Point = x => Point { a: 1 }\nf",
    );
    let (entry, host) = points(&tables);
    assert_eq!(
        refusal(&tables, host, entry),
        "no default for the type seed.Point -> Point"
    );
}
