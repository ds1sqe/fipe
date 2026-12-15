//! Defaulted spots, field facts and lexical scope.

use super::*;

#[test]
fn defaults_open_spots_and_pipe_are_recorded() {
    assert_eq!(
        ty("type Point { x: Integer, y: Integer = 0 }\nPoint -y 4 -x 3"),
        "Point"
    );
    assert_eq!(
        ty("type Point { x: Integer, y: Integer = 0 }\nPoint 3"),
        "Point"
    );
    assert_eq!(
        ty("type Point { x: Integer, y: Integer = 0 }\n1 | Point 1"),
        "Point"
    );
    assert_eq!(
        ty("dir = (width = 80) (cols = (width / 8)) => cols\ndir"),
        "Integer"
    );
    assert_eq!(
        ty("add = a b => a + b\nadd2 = add 2"),
        "Add<a> b, Literal b => a -> b"
    );
    let source = "f = a b c => c\n3 | f 1 2";
    let (_, typed, errors) = check(source, &Declarations::new());
    assert!(errors.is_empty(), "{errors:?}");
    let bound = typed
        .bound
        .values()
        .find(|b| b.supplies.iter().any(|(_, s)| matches!(s, Supply::Pipe(_))))
        .unwrap();
    assert!(matches!(bound.supplies.first(), Some((2, Supply::Pipe(_)))));
    assert_eq!(bound.open, []);
}

#[test]
fn invalid_host_default_is_reported_when_needed() {
    let mut declarations = Declarations::new();
    declarations
        .commands("f: (depth: U64 = True) -> Integer")
        .unwrap();
    let (_, _, errors) = check("f", &declarations);
    assert!(
        errors.iter().any(|e| matches!(
            &e.reason,
            Reason::Default { name, cause: Some(cause) }
                if name == "depth" && matches!(**cause, Reason::Mismatch { .. })
        )),
        "{errors:?}"
    );
    assert_eq!(check("f 2", &declarations).2, []);
}

#[test]
fn field_type_defaults_do_not_close_function_spots() {
    for text in [
        "type R { flag: Bool, xs: Vec<Integer>, queue: Deque<Integer>, maybe: Maybe<Integer>, unit: (), flags: [Bool; 2] }\nR",
        "type Inner { x: Integer = 2 }\ntype R { inner: Inner }\nR",
        "type Off: Bool where !self\ntype R { off: Off }\nR",
    ] {
        assert_eq!(ty(text), "R");
    }
    assert_eq!(
        ty("type On: Bool where self\ntype R { on: On }\nR"),
        "On -> R"
    );
    assert_eq!(ty("type R { n: Integer }\nR"), "Integer -> R");
    let mut declarations = Declarations::new();
    declarations.commands("f: (values: Vec<Integer>) -> Integer\ng: (values: Vec<Integer> = []) -> Integer").unwrap();
    for (source, open) in [("f", vec![0]), ("g", vec![])] {
        let (_, typed, errors) = check(source, &declarations);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(typed.bound[&(0, source.len())].open, open);
    }
}

#[test]
fn host_defaults_use_the_declaring_module_and_earlier_spots() {
    let mut declarations = Declarations::new();
    declarations.module("config", "pub base: Integer\npub f: (width: Integer = base) -> (cols: Integer = (width / 8)) -> Integer").unwrap();
    let (_, typed, errors) = check("use config\nconfig.f", &declarations);
    assert!(errors.is_empty(), "{errors:?}");
    let call = typed
        .bound
        .values()
        .find(|b| b.defaults.len() == 2)
        .unwrap();
    assert_eq!(call.open, []);
    declarations
        .module("config", "pub f: (width: Integer = missing) -> Integer")
        .unwrap();
    assert!(check("use config\nconfig.f", &declarations).2.iter().any(
        |e| matches!(&e.reason, Reason::Default { name, .. } if name == "width")
    ));
}

#[test]
fn program_field_defaults_are_checked_at_their_declaration() {
    for text in [
        "type R { n: Integer = True }",
        "x = True\ntype R { n: Integer = x }",
        "type R { width: Integer = 80, cols: Integer = (width / 8) }\nR",
    ] {
        let (_, _, errors) = check(text, &Declarations::new());
        if text.contains("True") {
            assert!(
                errors
                    .iter()
                    .any(|e| matches!(e.reason, Reason::Mismatch { .. })),
                "{text}: {errors:?}"
            );
        } else {
            assert!(errors.is_empty(), "{text}: {errors:?}");
        }
    }
}

#[test]
fn a_function_value_keeps_open_spot_order_but_no_defaults() {
    assert_eq!(ty("f = a b c => c\nh = f\n3 | h 1"), "a -> Integer");
    assert_eq!(ty("f = a (b = 2) c => c\nh = f\nh 1"), "a -> a");
    let source = "f = a b c => c\nh = f\n3 | h 1";
    let (_, typed, errors) = check(source, &Declarations::new());
    assert!(errors.is_empty(), "{errors:?}");
    let bound = typed
        .bound
        .values()
        .find(|b| b.supplies.iter().any(|(_, s)| matches!(s, Supply::Pipe(_))))
        .unwrap();
    assert_eq!(bound.open, [1]);
    assert!(matches!(bound.supplies.first(), Some((2, Supply::Pipe(_)))));
}

#[test]
fn constructor_facts_use_the_pipe_before_a_field_default() {
    let source = "type Point { x: Integer, y: Integer = 0 }\n1 | Point 1";
    let (module, typed, errors) = check(source, &Declarations::new());
    assert!(errors.is_empty(), "{errors:?}");
    let Some(fipe::ast::Entry::Line(id)) = module.entries.last() else {
        panic!()
    };
    let known = typed.known(*id).unwrap();
    assert_eq!(known.parts[0].1.range, known.parts[1].1.range);
    assert_eq!(known.parts[1].1.range.as_ref().unwrap().lo.to_string(), "1");
}

#[test]
fn collected_and_defaulted_fields_keep_known_facts() {
    let prefix =
        "type R { x: Integer, xs: Vec<Integer> } where self.xs.len == 3\n";
    assert_eq!(ty(&format!("{prefix}R 0 1 2 3")), "R");
    for call in ["R 0", "R 0 1 2"] {
        let (_, _, errors) =
            check(&format!("{prefix}{call}"), &Declarations::new());
        assert!(
            errors
                .iter()
                .any(|e| matches!(e.reason, Reason::Limit { .. })),
            "{call}: {errors:?}"
        );
    }
    assert_eq!(ty("type Pair<T> { x: T, y: T }\nPair True"), "Pair<Bool>");
}

#[test]
fn defaults_retain_each_receiving_instantiation() {
    let mut declarations = Declarations::new();
    declarations
        .commands("copy: (value: a) -> (other: a = value) -> a")
        .unwrap();
    let (_, typed, errors) =
        super::check("copy 1\ncopy \"text\"", &declarations);
    assert_eq!(errors, []);
    let meanings: Vec<_> = typed
        .default_instances
        .values()
        .map(|instance| {
            instance.typed.expr(instance.value).unwrap().to_string()
        })
        .collect();
    assert_eq!(meanings, ["Integer", "String"]);
    assert!(typed
        .default_instances
        .keys()
        .all(|(_, _, spot)| *spot == 1));
}

#[test]
fn a_limited_container_type_defaults_when_the_empty_value_is_proved() {
    assert_eq!(
        ty("type V8: Vec<U8> where self.len < 5\ntype R4 { v: V8 }\nR4"),
        "R4"
    );
    assert_eq!(
        ty("type V9: Vec<U8> where self.len > 0\ntype R8 { v: V9 }\nR8"),
        "V9 -> R8"
    );
}

#[test]
fn a_file_default_names_the_file_s_own_bindings() {
    use fipe::{
        ast::Entry, infer::infer, lex::lex, parse::parse, resolve::resolve,
    };
    let declarations = Declarations::new();
    let source = "limit = 5\n\
        pub f = (n = limit) => n\n\
        pub g = (a = 1) (b = (a + limit)) => b\n\
        pub type Rec { pub a: Integer, pub b: Integer = (limit + a) }";
    let files = vec![("m".to_string(), parse(lex(source)).unwrap())];
    for (text, expected) in [
        ("use m\nm.f", "Integer"),
        ("use m\nm.g", "Integer"),
        ("use m\nm.g 2", "Integer"),
        ("use m\nm.Rec 1", "Rec"),
    ] {
        let module = parse(lex(text)).unwrap();
        let resolved = resolve(&module, &declarations, &files).unwrap();
        let typed = infer(&module, &resolved, &declarations, &files)
            .unwrap_or_else(|errors| panic!("{text}: {errors:?}"));
        let Some(Entry::Line(id)) = module.entries.last() else {
            panic!()
        };
        assert_eq!(typed.expr(*id).unwrap().to_string(), expected, "{text}");
    }
}

#[test]
fn a_file_default_names_the_file_s_own_type() {
    use fipe::{
        ast::Entry, infer::infer, lex::lex, parse::parse, resolve::resolve,
    };
    let declarations = Declarations::new();
    let source = "limit = 5\n\
        pub type Point { pub x: Integer, pub y: Integer = 0 }\n\
        pub f = (p = (Point 1)) => p.x\n\
        pub g = (p = (Point 1 limit)) => p.y\n\
        pub same = (p = (Point 1)) => p\n\
        pub type R { pub a: Point = (Point 1), pub b: Integer = (a.x + 1) }";
    let files = vec![("m".to_string(), parse(lex(source)).unwrap())];
    for (text, expected) in [
        ("use m\nm.f", "Integer"),
        ("use m\nm.g", "Integer"),
        ("use m\nm.same", "Point"),
        ("use m\n(m.same).x", "Integer"),
        ("use m\nm.R", "R"),
        ("use m\n(m.R).a", "Point"),
        ("use m\n(m.R).b", "Integer"),
    ] {
        let module = parse(lex(text)).unwrap();
        let resolved = resolve(&module, &declarations, &files).unwrap();
        let typed = infer(&module, &resolved, &declarations, &files)
            .unwrap_or_else(|errors| panic!("{text}: {errors:?}"));
        let Some(Entry::Line(id)) = module.entries.last() else {
            panic!()
        };
        let ty = typed.expr(*id).unwrap();
        assert_eq!(ty.to_string(), expected, "{text}");
        // The file's type keeps its identity outside the file.
        if expected == "Point" {
            assert!(
                format!("{ty:?}").contains("File(\"m\")"),
                "{text}: {ty:?}"
            );
        }
    }
}
