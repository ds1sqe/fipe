//! Member obligations: a dot on a head whose type is not yet known is
//! solved once it is, carried by the scheme until then, and
//! `DotNeedsType` where its variable leaves the type. A `.name`
//! selector is the same dot on its parameter.

use super::{errors, kinds, run, ty};
use fipe::{infer::Reason, token::Source};
use std::fmt::Write;

const OLDER: &str = "older = days e => e.age > days * 86_400";

#[test]
fn a_scheme_carries_the_member_to_its_use() {
    let scheme = ty(OLDER);
    assert_eq!(
        scheme,
        "b.age: a, Mul a, Ord a, Literal a => a -> b -> Bool"
    );
    let text = format!("{OLDER}\nls -l /tmp | filter (older 7)");
    assert_eq!(ty(&text), "Vec<Entry>");
    // Never used: nothing leaves, nothing fails.
    assert!(run("h = e => e.x").1.is_ok());
    assert_eq!(kinds("k = e => e.name\nk"), [("Ambiguous", "e.name")]);
}

#[test]
fn a_member_solves_field_first_then_self_function() {
    let point = "type P { x: I64 }\nimpl P { dist = self q => self.x - q.x }\n";
    assert_eq!(ty(&format!("{point}(P 1).dist (P 2)")), "Integer");
    let text = "g = e => e.nope\ng (ls | head)";
    let [error] = errors(text).try_into().unwrap();
    let Reason::MissingMember { name, .. } = error.reason else {
        panic!("{:?}", error.reason)
    };
    let source = Source::new(text);
    assert_eq!(source.slice(error.span), Some("ls | head"));
    assert_eq!(name, "nope");
}

#[test]
fn a_member_whose_head_leaves_needs_a_type() {
    let text = "(f => 1) (x => x.name)";
    assert_eq!(kinds(text), [("Ambiguous", "x.name")]);
    // `Eq` alone does not default where its variable leaves.
    assert_eq!(kinds("[] == []"), [("Ambiguous", "==")]);
}

#[test]
fn a_selector_is_a_member_on_its_parameter() {
    assert_eq!(ty("s = .name"), "a.name: b => a -> b");
    assert_eq!(ty("s = .name\nls | map s"), "Vec<String>");
    assert_eq!(ty("ls | map .name"), "Vec<String>");
    assert_eq!(kinds("(f => 1) .name"), [("Ambiguous", ".name")]);
}

#[test]
fn named_member_types_fold_from_their_declarations() {
    assert_eq!(ty("type Named where self.name: String\nf: Named a => a -> String = x => x.name"), "Named a => a -> String");
    assert_eq!(
        ty("type Named where self.name: String\nf = x => x.name"),
        "a.name: b => a -> b"
    );
}

#[test]
fn packed_places_check_members_and_keep_only_receiver_operations() {
    let shape = "type Shape where self.area: F64\ntype Circle: Shape { radius: F64 }\nimpl Circle: Shape { area = self => self.radius * self.radius }\n";
    assert_eq!(ty(&format!("{shape}s: Shape = Circle 2\ns.area")), "F64");
    assert_eq!(
        ty(&format!("{shape}xs: Vec<Shape> = [Circle 2, Circle 3]")),
        "Vec<Shape>"
    );
    assert_ne!(errors(&format!("{shape}s: Shape = True")), []);
    assert_eq!(ty("x: Integer | String = 2\nf: (Integer | String) -> String = Integer n => show n, String s => s\nf x"), "String");
}

#[test]
fn member_words_dispatch_without_a_higher_kind() {
    assert_eq!(ty("(Just 1).map (x => x + 1)"), "Maybe<Integer>");
    assert_eq!(ty("[1, 2] | map (x => x + 1)"), "[Integer; 2]");
    assert_eq!(ty("\"a\" | concat \"b\""), "String");
}

#[test]
fn derived_members_follow_parts_and_recursive_shapes() {
    assert_eq!(ty("type Tree: Eq { Leaf(value: Integer), Branch(children: Vec<Tree>) }\n(Leaf 1) == (Leaf 2)"), "Bool");
    assert_eq!(ty("type P: Show { x: Integer }\nshow (P 2)"), "String");
    assert_ne!(
        errors("type P: Show { f: Integer -> Integer }\nshow (P (x => x))"),
        []
    );
    let shape = "type Shape where self.area: F64\ntype C: Shape { r: F64 }\nimpl C: Shape { area = self => self.r }\nf: Shape -> F64 = x => x.area\nC 2 | f";
    assert_eq!(ty(shape), "F64");
}

#[test]
fn array_concat_and_same_meaning_unions_check() {
    assert_eq!(
        ty("f: [Integer; 1] -> [Integer; 2] = a => a ++ a"),
        "[Integer; 1] -> [Integer; 2]"
    );
    assert_eq!(ty("x: I8 | U8 = 1"), "I8 | U8");
}

#[test]
fn supplied_members_use_the_last_spot_and_never_a_bare_name() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.commands("pub type Meter\nimpl Meter { scale: F64 -> Self -> F64 }\npub meter: Meter").unwrap();
    let module = super::module("meter.scale 2.0");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let fipe::ast::Entry::Line(id) = module.entries[0] else {
        panic!()
    };
    assert_eq!(typed.expr(id).unwrap().to_string(), "F64");
    assert!(declarations
        .commands
        .as_ref()
        .unwrap()
        .value("scale")
        .is_none());
    assert!(fipe::resolve::resolve(
        &super::module("scale"),
        &declarations,
        &[]
    )
    .is_err());
}

/// `depth` records, each with the next as its first field, the last with a
/// field of type `last`; then a use that reads, one that builds, and a
/// written claim, whose dispatch rows read every type.
fn nested_records(depth: usize, last: &str) -> String {
    let mut text = String::new();
    for level in 0..depth {
        writeln!(text, "type W{level} {{ a: W{}, b: Integer }}", level + 1)
            .unwrap();
    }
    writeln!(text, "type W{depth} {{ a: {last} }}").unwrap();
    text.push_str(
        "type T: Show { n: Integer }\n\
         impl T: Show { show = self => show self.n }\n\
         read: W0 -> Integer = w => w.b\n\
         a => W0 a 1",
    );
    text
}

#[test]
fn nested_records_read_each_level_once() {
    // An error in the last type is reported once per walk that reads it, so
    // the count shows how often a walk of the outer type comes back to it.
    let count =
        |depth| errors(&nested_records(depth, "Integer & String")).len();
    assert_eq!(count(3), count(9));
    for last in ["Integer", "Bool"] {
        assert_eq!(ty(&nested_records(40, last)), "W1 -> W0");
    }
}

#[test]
fn a_module_type_with_too_many_arguments_is_an_error_at_any_depth() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .module(
            "h",
            "pub type A { pub i: Integer, pub b: B }\n\
             pub type B { pub i: Integer, pub c: C }\n\
             pub type C { pub x: Maybe<Integer, Bool> }",
        )
        .unwrap();
    // The type of a file module's value reaches the script already checked.
    let files = [(
        String::from("m"),
        super::module("pub v: Maybe<Integer, Bool> = Nothing"),
    )];
    for text in [
        "use m.v\nx = v\n1",
        "use h\nuse m.v\nf: h.A -> Integer = a => a.i\nx = v\n1",
        "use h\nf: h.A -> h.A = a => a\n1",
        "use h\nf: h.A -> Integer = a => a.i\n1",
        "use h\nf: h.C -> h.C = c => c\n1",
    ] {
        let errors = fipe::check::check(
            &super::module(text),
            &declarations,
            &files,
            fipe::check::Options::default(),
        )
        .expect_err(text);
        let errors = format!("{errors:?}");
        assert!(errors.contains("TooManyTypeArguments"), "{text}: {errors}");
    }
}
