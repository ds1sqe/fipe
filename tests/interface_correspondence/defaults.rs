//! Declaration defaults, their dependencies and their scope.

use super::*;

#[test]
fn supplied_owners_defaults_and_annotation_limits_are_original() {
    let a="pub type Probe where self.inspect: Integer\npub type resource Rd<T>\nimpl Rd<a>: Probe {inspect: (self: Self) -> Integer}";
    let b="pub type Probe where self.inspect: Integer\npub type resource Rd<U>\nimpl Rd<b>: Probe {inspect: (self: Self) -> Integer}";
    matches(a, b, "inspect");
    let i = checked_declarations(a);
    let c = &i.members()[index(&i, "inspect")];
    assert!(
        matches!(&c.member.owner,Some(Type::Named{arguments,..}) if arguments==&[Type::Var(Var(0))])
    );
    refuses(a,"pub type Probe where self.inspect: String\npub type resource Rd<T>\nimpl Rd<a>: Probe {inspect: (self: Self) -> String}","inspect");
    refuses(
        "pub type Mark where self.mark: Integer\npub f: Mark a => a -> a",
        "pub type Mark where self.mark: String\npub f: Mark a => a -> a",
        "f",
    );
    matches(
        "pub type R<T = Integer> {pub value: T}\npub f: R<a> -> a",
        "pub type R<U = Integer> {pub value: U}\npub f: R<b> -> b",
        "f",
    );
    refuses(
        "pub type R<T = Integer> {pub value: T}\npub f: R<a> -> a",
        "pub type R<T = String> {pub value: T}\npub f: R<a> -> a",
        "f",
    );
}
#[test]
fn method_code_defaults_follow_actual_selected_helpers() {
    let a="pub type R {pub n: Integer}\nimpl R {pub pick: (self: Self) -> Integer = self => self.n + 1}\npub f: (seed: R) -> (copy: Integer = seed.pick) -> Integer";
    let b="pub type R {pub n: Integer}\nimpl R {pub pick: (self: Self) -> Integer = self => self.n + 2}\npub f: (seed: R) -> (copy: Integer = seed.pick) -> Integer";
    refuses(a, b, "f");
    matches(
        a,
        &format!("{a}\npub unrelated: R -> Integer = seed => f seed"),
        "f",
    );
}

#[test]
fn provided_files_participate_in_default_helper_contracts() {
    let declarations = host(
        "use helper\npub f: (value: Integer = (helper.value 3)) -> Integer",
    );
    let a = vec![(
        "helper".into(),
        parse(lex("pub value: Integer -> Integer = n => n + 1")).unwrap(),
    )];
    let b = vec![(
        "helper".into(),
        parse(lex(
            "## shifted\npub unrelated = 90\npub value: Integer -> Integer = n => n + 1",
        ))
        .unwrap(),
    )];
    let changed = vec![(
        "helper".into(),
        parse(lex("pub value: Integer -> Integer = n => n + 2")).unwrap(),
    )];
    let a = CheckedDeclarations::check(&declarations, &a, Limits::default())
        .unwrap();
    let b = CheckedDeclarations::check(&declarations, &b, Limits::default())
        .unwrap();
    let changed =
        CheckedDeclarations::check(&declarations, &changed, Limits::default())
            .unwrap();
    b.compatible(&a, &[index(&a, "f")], Limits::default())
        .unwrap();
    assert!(matches!(
        changed.compatible(&a, &[index(&a, "f")], Limits::default()),
        Err(Error::IncompatibleDeclaration { .. })
    ));
}
#[test]
fn field_defaults_constructors_bounds_and_returned_heads() {
    refuses(
        "pub type R {pub n: Integer = 10}\npub f: R -> Integer",
        "pub type R {pub n: Integer = 11}\npub f: R -> Integer",
        "f",
    );
    refuses(
        "pub type R {A(n: Integer), B}\npub f: R -> Integer",
        "pub type R {A(n: String), B}\npub f: R -> Integer",
        "f",
    );
    refuses(
        "pub type R<T: Eq> {pub n: T}\npub f: R<a> -> a",
        "pub type R<T: Eq & Show> {pub n: T}\npub f: R<a> -> a",
        "f",
    );
    refuses(
        "pub f: Integer -> Integer -> Integer = x => (y => x + y)",
        "pub f: Integer -> Integer -> Integer = x y => x + y",
        "f",
    );
    matches("pub answer = 1", "## shifted\npub answer = 1", "answer");
    refuses("pub answer = 1", "pub answer = \"one\"", "answer");
}

#[test]
fn defaults_and_initializers_request_no_execution() {
    let source = "pub effect: () -> Integer\npub initializer: Integer = (effect ())\npub f: (value: Integer = (effect ())) -> Integer\npub fault: (value: Integer = (1 / 0)) -> Integer";
    let a = checked_declarations(source);
    let b = checked_declarations(source);
    b.compatible(&a, &[index(&a, "f"), index(&a, "fault")], Limits::default())
        .unwrap();
    assert!(
        a.members()
            .iter()
            .find(|s| s.member.name == "effect")
            .unwrap()
            .member
            .provider
    );
}

#[test]
fn lazy_constructor_defaults_see_only_their_own_earlier_fields() {
    let source =
        "n = True\npub type S {A(n: Bool), B(x: Integer = n)}\npub f: S -> ()";
    matches(source, source, "f");
    refuses(source, &source.replace("n = True", "n = False"), "f");
}

#[test]
fn written_annotation_and_head_defaults_keep_earlier_bindings() {
    let annotated = "seed = True\npub keep: (seed: Integer) -> (copy: Integer = seed) -> Integer = seed copy => copy";
    matches(
        annotated,
        &annotated.replace("seed = True", "seed = False"),
        "keep",
    );
    let signature = "pub keep: (x: Integer) -> (y: Integer) -> (z: Integer = x) -> Integer = x y z => z";
    refuses(signature, &signature.replace("= x)", "= y)"), "keep");
    let head = "seed = True\npub keep: Integer -> Integer -> Integer = seed (copy = seed) => copy";
    matches(head, &head.replace("seed = True", "seed = False"), "keep");
    let tuple = "pub keep: (Integer * Integer) -> Integer -> Integer = (x, y) (copy = x) => copy";
    matches(
        tuple,
        &tuple.replace("(x, y) (copy = x)", "(a, b) (copy = a)"),
        "keep",
    );
    refuses(tuple, &tuple.replace("copy = x", "copy = y"), "keep");
}

#[test]
fn defaulted_named_parameters_are_universal_and_query_order_independent() {
    let source = "pub type Box<T = Integer> {pub value: T}\npub get: Box";
    matches(source, &format!("pub echo: a -> a\n{source}"), "get");
    matches(
        source,
        &source
            .replace("<T = Integer>", "<U = Integer>")
            .replace("value: T", "value: U"),
        "get",
    );
    refuses(source, &source.replace("T = Integer", "T = String"), "get");
    let result = checked_declarations(source);
    let schema = &result.members()[index(&result,"get")].named.iter().find(|n| matches!(&n.shape.ty, Type::Named{name,..} if name.name == "Box")).unwrap().shape;
    assert!(
        matches!(&schema.ty, Type::Named{arguments,..} if arguments == &[Type::Var(Var(0))])
    );
    assert_eq!(schema.constructors[0].fields[0].ty, Type::Var(Var(0)));
}
