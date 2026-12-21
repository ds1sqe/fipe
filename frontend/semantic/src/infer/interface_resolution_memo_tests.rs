use super::*;
use crate::hir::origin::Origin;

#[test]
fn projector_rechecks_a_bound_file_and_its_expression() {
    use crate::resolve::sources::{Data, OwnedBinding, OwnedSource, Prepared};
    let declarations = Declarations::new();
    let sources = vec![
        OwnedSource {
            name: "target".into(),
            text: "pub n = 7".into(),
            dependencies: vec![],
        },
        OwnedSource {
            name: "owner".into(),
            text: "use leaf.n\npub answer = n".into(),
            dependencies: vec!["target".into()],
        },
    ];
    let modules = sources
        .iter()
        .map(|source| {
            let module =
                crate::parse::parse(crate::lex::lex(&source.text)).unwrap();
            (source.name.clone(), module)
        })
        .collect();
    let input = Prepared(Rc::new(Data {
        modules,
        sources,
        bindings: vec![OwnedBinding {
            owner: "owner".into(),
            local: "leaf".into(),
            target: "target".into(),
        }],
        declarations: declarations.clone(),
    }));
    let mut meter = DeclarationMeter::new(Limits::default());
    let mut probes = Probes::default();
    let mut projector = Projector::new(
        &declarations,
        input.context(),
        &[],
        &[],
        &mut meter,
        &mut probes,
    );
    let origin = Origin::File(String::from("owner"));
    let (site, value) =
        binding_named(projector.module(&origin).unwrap(), "answer").unwrap();
    let contract = projector.foreign_contract(&origin, site).unwrap();
    assert_eq!(contract.member.origin, origin);
    let body = contract.body.as_ref().unwrap();
    assert_eq!(body.value, value);
    let resolved = projector.resolved_expression(body, &[], None).unwrap();
    assert_eq!(
        resolved.imports[0].root,
        Origin::File(String::from("target"))
    );
    assert_eq!(
        resolved.imports[0].targets,
        [Target::Value {
            origin: Origin::File(String::from("target")),
            name: String::from("n")
        }]
    );
}

type ResolutionInput = (Origin, usize, Vec<(String, Span)>, Option<String>);

fn resolutions(
    declarations: &Declarations,
    inputs: &[ResolutionInput],
    bypass: bool,
) -> Vec<Rc<Resolved>> {
    let mut meter = DeclarationMeter::new(Limits::default());
    let mut probes = Probes {
        bypass,
        ..Probes::default()
    };
    let mut projector = Projector::new(
        declarations,
        SourceContext::raw(&[]),
        &[],
        &[],
        &mut meter,
        &mut probes,
    );
    inputs
        .iter()
        .map(|(origin, expression, spots, owner)| {
            let module = Rc::new(projector.module(origin).unwrap().clone());
            projector
                .resolved_expression(
                    &SourceExpression {
                        origin: origin.clone(),
                        module,
                        value: ExprId(*expression),
                    },
                    spots,
                    owner.as_deref(),
                )
                .unwrap()
        })
        .collect()
}

#[test]
fn expression_resolution_keys_every_input() {
    let mut declarations = Declarations::new();
    let text = "pub type A { pub x: Integer }\npub type B { pub y: Integer }\npub helper: Integer\npub value: (x: Integer) -> (y: Integer = (x, Self.x, helper)) -> Integer\npub other: (y: Integer = B.y) -> Integer\n";
    declarations.module("m", text).unwrap();
    declarations.module("n", text).unwrap();
    let module = &declarations.modules[0].module;
    let expression = module
        .expressions
        .iter()
        .position(|e| matches!(&e.kind, ExprKind::Tuple(_)))
        .unwrap();
    let other = module
        .expressions
        .iter()
        .position(|e| {
            matches!(&e.kind,
        ExprKind::Name(name) if name.segments.first().is_some_and(|s| s == "B"))
        })
        .unwrap();
    let origin = Origin::Host(String::from("m"));
    let first = (
        origin.clone(),
        expression,
        vec![(String::from("x"), Span { start: 1, end: 2 })],
        None,
    );
    let inputs = [
        first.clone(),
        (
            Origin::Host(String::from("n")),
            expression,
            first.2.clone(),
            None,
        ),
        (origin.clone(), other, first.2.clone(), None),
        (
            origin.clone(),
            expression,
            vec![(String::from("x"), Span { start: 3, end: 4 })],
            None,
        ),
        (origin, expression, first.2.clone(), Some(String::from("A"))),
        first,
    ];
    let fresh = resolutions(&declarations, &inputs, true);
    let memo = resolutions(&declarations, &inputs, false);
    assert_eq!(fresh, memo);
    for resolved in &fresh[1..5] {
        assert_ne!(fresh[0], *resolved);
    }
    assert!(Rc::ptr_eq(&memo[0], &memo[5]));
}

#[test]
fn resolution_dies_with_its_input_set() {
    let mut first = Declarations::new();
    first
        .module("m", "pub value: (x: Integer = missing) -> Integer")
        .unwrap();
    let mut second = first.clone();
    second.commands("pub missing: Integer").unwrap();
    let module = &first.modules[0].module;
    let expression = module
        .expressions
        .iter()
        .position(|e| {
            matches!(&e.kind,
        ExprKind::Name(name) if super::super::last(name) == "missing")
        })
        .unwrap();
    let inputs = [(
        Origin::Host(String::from("m")),
        expression,
        Vec::new(),
        None,
    )];
    let a = resolutions(&first, &inputs, false);
    let b = resolutions(&second, &inputs, false);
    assert_ne!(a, b);
    assert_eq!(b, resolutions(&second, &inputs, true));
}
