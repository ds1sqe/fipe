//! Dispatch records for members, operators, literals and limits.

use super::*;

#[test]
fn member_chains_keep_each_field_index() {
    let source = "type Inner { first: Bool, n: Integer }\ntype Outer { inner: Inner }\no = Outer (Inner { first: True, n: 3 })\no.inner.n";
    let (module, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let fipe::ast::Entry::Line(value) = module.entries.last().unwrap() else {
        panic!()
    };
    let span = module.expr(*value).unwrap().span;
    let steps = &typed.accesses[&(span.start, span.end)];
    assert_eq!(steps.len(), 2);
    assert!(matches!(
        steps[0].selected,
        fipe::typed::Selected::Field { index: 0, .. }
    ));
    assert!(matches!(
        steps[1].selected,
        fipe::typed::Selected::Field { index: 1, .. }
    ));
    assert_eq!(steps[1].result.to_string(), "Integer");
}

#[test]
fn operators_record_concrete_and_generic_implementations() {
    for (source, generic) in [("1 + 2", false), ("add = x y => x + y", true)] {
        let (_, typed, errors) = super::check(source, &Declarations::new());
        assert_eq!(errors, []);
        let start = source.find('+').unwrap();
        let selected = &typed.selected[&(start, start + 1)];
        assert_eq!(
            matches!(selected, fipe::typed::Selected::Member { .. }),
            generic
        );
        if !generic {
            assert!(matches!(selected, fipe::typed::Selected::Declared { .. }));
            let binding = &typed.bound[&(start, start + 1)];
            assert_eq!(
                binding
                    .supplies
                    .iter()
                    .map(|(spot, _)| *spot)
                    .collect::<Vec<_>>(),
                [1, 0]
            );
            assert_eq!(
                typed.callee_types[&(start, start + 1)].to_string(),
                "Integer -> Integer -> Integer"
            );
        }
    }
}

#[test]
fn program_literals_retain_the_selected_reader() {
    let source = "type Mask: Literal { bits: U8 }\nimpl Mask: Literal { literal = f => Self 0 }\nm: Mask = 0b0000_1111";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let start = source.rfind("0b").unwrap();
    let fipe::typed::Selected::Value { site, .. } =
        &typed.selected[&(start, source.len())]
    else {
        panic!()
    };
    assert_eq!(&source[site.start..site.end], "literal");
}

#[test]
fn generic_members_record_field_and_member_dispatch_rows() {
    let source = "type Record { n: Integer }\nget = r => r.n\na = get (Record 4)\ninc = n => n + 1\ninc a";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let field = typed.dispatch.iter().find(|d| d.name == "n").unwrap();
    assert!(field.rows.iter().any(|r| matches!(
        r.selected,
        fipe::typed::Selected::Field { index: 0, .. }
    )));
    for row in field.rows.iter().filter(|row| {
        matches!(row.selected, fipe::typed::Selected::Field { .. })
    }) {
        assert_eq!(row.receiver_spot, Some(0));
    }
    let add = typed.dispatch.iter().find(|d| d.name == "add").unwrap();
    let integer = add
        .rows
        .iter()
        .find(|r| r.receiver.to_string() == "Integer")
        .unwrap();
    assert_eq!(integer.receiver_spot, Some(1));
    assert!(matches!(
        integer.selected,
        fipe::typed::Selected::Declared { .. }
    ));
}

#[test]
fn dispatch_keeps_each_overload_argument_meaning() {
    let source = "type W { n: F64 }\ntype V: Mul<F64> & Mul<W> { x: F64 }\nimpl V: Mul<F64> { mul = k self => Self (self.x * k) }\nimpl V: Mul<W> { mul = w self => Self (self.x * w.n) }\nscale = x y => x * y\nv = V 1.0\nk = 2.0\nscale v k";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let dispatch = typed.dispatch.iter().find(|d| d.name == "mul").unwrap();
    let arguments: Vec<_> = dispatch
        .rows
        .iter()
        .filter(|row| row.receiver.to_string() == "V")
        .map(|row| row.argument.as_ref().unwrap().to_string())
        .collect();
    assert_eq!(arguments, ["F64", "W"]);
}

#[test]
fn limits_retain_local_and_supplied_test_functions() {
    let mut declarations = Declarations::new();
    declarations.commands("accept: I64 -> ()").unwrap();
    let (module, typed, errors) = super::check(
        "type Positive: Integer where self > 0\nf = n => accept n",
        &declarations,
    );
    assert_eq!(errors, []);
    let local = typed
        .tests
        .iter()
        .find(|test| test.owner.to_string() == "Positive")
        .unwrap();
    assert!(local.expression.is_none());
    assert_eq!(typed.expr(local.value).unwrap().to_string(), "Bool");
    assert!(module.expr(local.value).is_some());
    let supplied: Vec<_> = typed
        .tests
        .iter()
        .filter(|test| test.owner.to_string() == "I64")
        .collect();
    assert_eq!(supplied.len(), 2);
    for test in supplied {
        let expression = test.expression.as_ref().unwrap();
        assert_eq!(
            expression.typed.expr(expression.value).unwrap().to_string(),
            "Bool"
        );
    }
}

#[test]
fn supplied_generic_limit_tests_keep_their_parameter_assumptions() {
    let mut declarations = Declarations::new();
    declarations.commands("type Box<T: Eq> { v: T } where self.v == self.v\nkeep: Box<Integer> -> ()\nget: Box<Integer>").unwrap();
    let (_, typed, errors) = super::check("keep get", &declarations);
    assert_eq!(errors, []);
    let functions: Vec<_> = typed
        .tests
        .iter()
        .filter(|test| test.owner.to_string().starts_with("Box"))
        .collect();
    assert_eq!(functions.len(), 1);
    assert!(functions[0].expression.is_some());
}

#[test]
fn literal_patterns_record_equality_and_preparation() {
    for source in [
        "f: Integer -> String = { 0 => \"a\", _ => \"b\" }",
        "f: String -> String = { \"x\" => \"a\", _ => \"b\" }",
        "type Mask: Literal & Eq { bits: U8 }\nimpl Mask: Literal { literal = f => Self 0 }\nf: Mask -> String = { 0 => \"a\", _ => \"b\" }",
    ] {
        let (module, typed, errors) = super::check(source, &Declarations::new());
        assert_eq!(errors, [], "{source}");
        assert_eq!(typed.pattern_equals.len(), 1);
        let comparison = typed.pattern_equals.values().next().unwrap();
        let fipe::ast::Entry::Line(line) = module.entries.last().unwrap() else { panic!() };
        let fipe::ast::ExprKind::Bind { value, .. } = module.expr(*line).unwrap().kind else { panic!() };
        let fipe::ast::ExprKind::Arms(arms) = &module.expr(value).unwrap().kind else { panic!() };
        let span = module.pattern(arms[0].patterns[0]).unwrap().span;
        assert!(typed.selected.contains_key(&(span.start, span.end)));
        assert!(!matches!(comparison.selected, fipe::typed::Selected::Static { .. }));
    }
    let source = "type Mask: Literal { bits: U8 }\nimpl Mask: Literal { literal = f => Self 0 }\nf: Mask -> String = { 0 => \"a\", _ => \"b\" }";
    let (_, _, errors) = super::check(source, &Declarations::new());
    assert!(errors.iter().any(|error| matches!(&error.reason, Reason::MissingClaim { claim, .. } if claim.to_string() == "Eq")));
}

#[test]
fn dispatch_rows_keep_one_receiver_up_to_its_variable_names() {
    let source = "a = { Just v => 1, Nothing => 0 }\nb = { Just v => 1, Nothing => 0 }\nsame = x y => x == y\nsame 1 2";
    let (_, typed, errors) = super::check(source, &Declarations::new());
    assert_eq!(errors, []);
    let eq = typed.dispatch.iter().find(|d| d.name == "eq").unwrap();
    let maybe: Vec<_> = eq
        .rows
        .iter()
        .map(|row| row.receiver.to_string())
        .filter(|receiver| receiver.starts_with("Maybe<"))
        .collect();
    assert_eq!(maybe.len(), 1, "{maybe:?}");
}
