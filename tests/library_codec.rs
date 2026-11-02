use fipe::{
    check,
    decl::Declarations,
    lex::lex,
    library::{self, Limits},
    parse::parse,
};
#[test]
fn profiles_preserve_canonical_leaf_aliases() {
    for (sources, count, imports) in [
        (library::csv::SOURCES, 3, "use std.codec.csv.Row as R\nuse std.codec.csv.Table\nr: R = R [\"x\"]\nTable Nothing [r]"),
        (library::yaml::SOURCES, 3, "use std.codec.yaml.Document as D\nuse std.codec.yaml.Number\nx: D = Number \"2\"\nx"),
        (library::codec::SOURCES, 5, "use std.codec.json\nuse std.codec.yaml\nuse std.codec.json.Value as J\nuse std.codec.yaml.Document as Y\nuse std.codec.csv.Row as C\nx: J = json.Number \"2\"\ny: Y = yaml.Number \"2\"\nz: C = C [\"2\"]\n(x,y,z)"),
    ] {
        let declarations = Declarations::new();
        let files = library::prepare(sources, &["std"], &declarations, Limits { modules: count, source_bytes: sources.iter().map(|s| s.text.len()).sum() }).unwrap();
        assert_eq!(files.len(), count);
        let module = parse(lex(imports)).unwrap();
        check::check(&module, &declarations, &files, check::Options::default()).unwrap();
    }
}
