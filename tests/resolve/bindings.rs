//! Binding order, pattern heads, gates and conflicts at declarations.

use super::*;

#[test]
fn bare_names_follow_the_lookup_order_and_shadow() {
    let text = "x = 1\nx\nfs\nls\nshow\ncat nope\nx = 2\nx";
    let (parsed, resolved) = ok(text);
    let source = Source::new(text);
    let [Entry::Line(_), Entry::Line(first), .., Entry::Line(last)] =
        parsed.entries.as_slice()
    else {
        panic!()
    };
    let Target::Local { site } = resolved.expr(*first).unwrap() else {
        panic!()
    };
    assert_eq!(*site, Span { start: 0, end: 1 });
    let Target::Local { site } = resolved.expr(*last).unwrap() else {
        panic!()
    };
    assert_eq!(source.slice(*site), Some("x"));
    assert_eq!(site.start, text.rfind("x = 2").unwrap());
    assert_eq!(
        target(text, &parsed, &resolved, "fs"),
        &Target::Module(Origin::Host("fs".into()))
    );
    assert_eq!(
        target(text, &parsed, &resolved, "ls"),
        &value(Origin::Commands, "ls")
    );
    assert_eq!(
        target(text, &parsed, &resolved, "show"),
        &value(Origin::Prelude, "show")
    );
    assert_eq!(target(text, &parsed, &resolved, "nope"), &Target::Word);

    assert_eq!(errors("nope 1"), [(Reason::UnknownName, Some("nope"))]);
    assert_eq!(errors("nope"), [(Reason::UnknownName, Some("nope"))]);
    assert_eq!(
        errors("cat nope.x"),
        [(Reason::UnknownName, Some("nope.x"))]
    );
    assert_eq!(errors("1 | nope"), [(Reason::UnknownName, Some("nope"))]);
}

#[test]
fn bindings_are_sequential_and_an_arm_binding_sees_itself() {
    // No hoisting: a use above the binding does not see it.
    assert_eq!(
        errors("f 1\nf = a => a + 1"),
        [(Reason::UnknownName, Some("f"))]
    );
    assert_eq!(errors("g 1\ng = 2"), [(Reason::UnknownName, Some("g"))]);
    // In argument position an unbound name is still text.
    let (parsed, resolved) = ok("cat f\nf = 1");
    let Entry::Line(call) = parsed.entries[0] else {
        panic!()
    };
    let ExprKind::Call { arguments, .. } = &parsed.expr(call).unwrap().kind
    else {
        panic!()
    };
    let fipe::ast::ArgumentKind::Positional(word) = &arguments[0].kind else {
        panic!()
    };
    assert_eq!(resolved.expr(*word), Some(&Target::Word));
    // An arm binding's own name is in scope in its arms.
    let (parsed, resolved) = ok("f = n => f n");
    let Entry::Line(line) = parsed.entries[0] else {
        panic!()
    };
    let ExprKind::Bind { value: arms, .. } = &parsed.expr(line).unwrap().kind
    else {
        panic!()
    };
    let ExprKind::Arms(arms) = &parsed.expr(*arms).unwrap().kind else {
        panic!()
    };
    let ExprKind::Call { callee, .. } =
        &parsed.expr(arms[0].body).unwrap().kind
    else {
        panic!()
    };
    assert_eq!(
        resolved.expr(*callee),
        Some(&Target::Local {
            site: Span { start: 0, end: 1 }
        })
    );
    // Mutual recursion across bindings is an unknown name at the first.
    assert_eq!(
        errors("even = n => odd n\nodd = n => even n"),
        [(Reason::UnknownName, Some("odd"))]
    );
    // A second binding shadows, at file level as in a block.
    let (parsed, resolved) = ok("f = a => 1\nf = b => 2\nf 3");
    let Entry::Line(call) = parsed.entries[2] else {
        panic!()
    };
    let ExprKind::Call { callee, .. } = &parsed.expr(call).unwrap().kind else {
        panic!()
    };
    assert_eq!(
        resolved.expr(*callee),
        Some(&Target::Local {
            site: Span { start: 11, end: 12 }
        })
    );
    assert_eq!(
        errors("{ h 1\n h = a => a }"),
        [(Reason::UnknownName, Some("h"))]
    );
    // The members of one impl see each other in any order.
    let (parsed, resolved) = ok("type P {}\n\
        impl P { even = n => Self.odd n, odd = n => Self.even n }");
    let text =
        "type P {}\nimpl P { even = n => Self.odd n, odd = n => Self.even n }";
    assert_eq!(
        target(text, &parsed, &resolved, "Self.odd"),
        &Target::TypeMember {
            ty: Box::new(Target::SelfType),
            member: "odd".into()
        }
    );
}

#[test]
fn heads_bind_in_order_and_patterns_resolve_constructors() {
    ok("f = a (b = a) => a + b\nJust x = find ./a\nx\n[:e] = find ./b\ne\nEntry { name, .. } = e\nname\nm: Maybe<I64> = [:1]\nn = { Nothing => 0, Just v => v }");
    assert_eq!(
        errors("f = (b = a) a => b"),
        [(Reason::UnknownName, Some("a"))]
    );
    assert_eq!(errors("Nope x = 1"), [(Reason::UnknownName, Some("Nope"))]);
    assert_eq!(
        errors("Nope { x } = 1"),
        [(Reason::UnknownType, Some("Nope"))]
    );
    assert_eq!(errors("m: Nope = 1"), [(Reason::UnknownType, Some("Nope"))]);
    let (parsed, resolved) = ok("m: Maybe<t> = Nothing");
    let Entry::Line(line) = parsed.entries[0] else {
        panic!()
    };
    let ExprKind::Bind {
        annotation: Some(annotation),
        ..
    } = &parsed.expr(line).unwrap().kind
    else {
        panic!()
    };
    assert_eq!(
        resolved.ty(*annotation),
        Some(&Target::Type {
            origin: Origin::Prelude,
            name: "Maybe".into()
        })
    );
}

#[test]
fn the_case_rule_duplicates_and_declaration_forms_are_located() {
    assert_eq!(
        errors("type point {}"),
        [(Reason::CaseRule { uppercase: true }, Some("point"))]
    );
    assert_eq!(
        errors("type S { circle(r: F64) }"),
        [(Reason::CaseRule { uppercase: true }, Some("circle"))]
    );
    assert_eq!(
        errors("type P { X: I64 }"),
        [(Reason::CaseRule { uppercase: false }, Some("X"))]
    );
    assert_eq!(
        errors("Point = 1"),
        [(Reason::CaseRule { uppercase: false }, Some("Point"))]
    );
    // A record type and its constructor share the name: one duplicate.
    let duplicate = Reason::Duplicate {
        first: Span { start: 5, end: 6 },
    };
    assert_eq!(
        errors("type A {}\ntype A {}"),
        [(duplicate.clone(), Some("A"))]
    );
    assert_eq!(
        errors("type A { x: I64 }\ntype A { x: I64 }"),
        [(duplicate, Some("A"))]
    );
    for text in [
        "pub len: Vec<a> -> U64",
        "type Rd",
        "x: (a: I64) -> I64 = y => y",
        "type P { x: I64 }\nimpl P { n: I64 }",
    ] {
        assert_eq!(errors(text)[0].0, Reason::DeclarationForm, "{text}");
    }
    ok("f: Show a => a -> a = x => x");
    ok("type T<A> {}");
    assert_eq!(
        errors("type Rd<Api>"),
        [(Reason::DeclarationForm, Some("Rd"))]
    );
    assert_eq!(errors("Self 1"), [(Reason::SelfOutsideBody, Some("Self"))]);
    let (parsed, resolved) = ok("pub type P { pub x: I64, y: I64 = x }\nimpl P { f = Self 1, g = self => self.x }\nP 1 | .g");
    assert_eq!(resolved.exports.len(), 2);
    assert_eq!(resolved.exports[0].name, "P");
    assert!(matches!(
        resolved.exports[1].target,
        Target::Constructor { .. }
    ));
    let text = "pub type P { pub x: I64, y: I64 = x }\nimpl P { f = Self 1, g = self => self.x }\nP 1 | .g";
    assert_eq!(target(text, &parsed, &resolved, "Self"), &Target::SelfType);
    assert!(errors("type P {}\nimpl P { g = self => self }\ng")
        .iter()
        .any(|(reason, _)| *reason == Reason::UnknownName));
}

#[test]
fn gate_constructor_conflict_points_at_the_first_definition() {
    let parsed = module("type Gate: Integer where self > 0\ntype Sum { Gate }");
    let errors = resolve(&parsed, &host(), &[]).unwrap_err();
    assert!(errors.iter().any(|error| matches!(error.reason, Reason::Duplicate { first } if first.start == 5 && first != error.span)), "{errors:?}");
}

#[test]
fn a_default_may_not_name_the_binding_it_belongs_to() {
    for text in [
        "f = (n = f) => n",
        "h = (n = 1) (m = h) => n + m",
        "a = (n = 1) (m = (a 2)) => n + m",
    ] {
        let found = errors(text);
        assert!(
            found
                .iter()
                .any(|(reason, _)| *reason == Reason::SelfDefault),
            "{text}: {found:?}"
        );
    }
    // A local arm binding is the same case, not an enclosing local.
    assert_eq!(
        errors("g = x => { h = (m = h) => m\n  h 1 }"),
        [(Reason::SelfDefault, Some("h"))]
    );
    // The body may name its binding; a default may name another one.
    ok("f = n => f n");
    ok("k = 5\nf = (m = k) => m");
    ok("f = x => { g = (m = f) => m\n  g 1 }");
}

#[test]
fn a_constructor_as_a_binding_pattern_is_not_a_case_rule_error() {
    assert!(resolve(&module("Nothing = Just 1"), &host(), &[]).is_ok());
    assert_eq!(
        errors("Point = 1"),
        [(Reason::CaseRule { uppercase: false }, Some("Point"))]
    );
}
