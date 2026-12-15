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
        (library::csv::SOURCES, 7, "use std.codec.csv.Row as R\nuse std.codec.csv.Table\nr: R = R [\"x\"]\nTable Nothing [r]"),
        (library::yaml::SOURCES, 10, "use std.codec.yaml.Document as D\nuse std.codec.yaml.Number\nx: D = Number \"2\"\nx"),
        (library::codec::SOURCES, 21, "use std.codec.json\nuse std.codec.yaml\nuse std.codec.json.Value as J\nuse std.codec.yaml.Document as Y\nuse std.codec.csv.Row as C\nx: J = json.Number \"2\"\ny: Y = yaml.Number \"2\"\nz: C = C [\"2\"]\n(x,y,z)"),
    ] {
        let declarations = Declarations::new();
        let source_bytes = sources.iter().map(|s| s.text.len()).sum();
        assert_eq!(library::prepare(sources, &["std"], &declarations, Limits { modules: count - 1, source_bytes }), Err(library::Error::ModuleLimit));
        assert_eq!(library::prepare(sources, &["std"], &declarations, Limits { modules: count, source_bytes: source_bytes - 1 }), Err(library::Error::SourceByteLimit));
        let files = library::prepare(sources, &["std"], &declarations, Limits { modules: count, source_bytes: sources.iter().map(|s| s.text.len()).sum() }).unwrap();
        assert_eq!(files.len(), count);
        let mut imports = String::from(imports);
        for (namespace, prefix, members) in [
            ("csv", "C", &["Row", "Table", "Header", "Newline", "Options", "Reason", "Step", "ParseLimits", "EncodeLimits", "IntegerLimits", "ParseError", "ConversionError", "EncodeError", "DecodeError"][..]),
            ("yaml", "Y", &["Document", "Reason", "Step", "ParseLimits", "EncodeLimits", "IntegerLimits", "ParseError", "ConversionError", "EncodeError", "DecodeError"][..]),
            ("json", "J", &["Value", "Reason", "Step", "ParseLimits", "EncodeLimits", "IntegerLimits", "ParseError", "ConversionError", "EncodeError", "DecodeError"][..]),
        ] {
            if sources.iter().any(|s| s.name == format!("std.codec.{namespace}")) {
                for member in members {
                    imports = format!("use std.codec.{namespace}.{member} as {prefix}{member}\n{imports}");
                }
            }
        }
        let module = parse(lex(&imports)).unwrap();
        check::check(&module, &declarations, &files, check::Options::default()).unwrap();
        if count == 21 {
            let wrong = parse(lex("use std.codec.json\nuse std.codec.yaml\nvalue: json.Value = yaml.Null")).unwrap();
            let errors = check::check(&wrong, &declarations, &files, check::Options::default()).unwrap_err();
            assert!(errors.iter().any(|error| matches!(error, check::Error::Type(error) if matches!(error.reason, fipe::infer::Reason::Mismatch { .. }))));
        }

    }
}
