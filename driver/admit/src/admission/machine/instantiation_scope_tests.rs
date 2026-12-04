use super::*;
use crate::admission::RunLimits;
use crate::value::typework;
use crate::vm::stepping::apply_instantiation;
use alloc::{vec, vec::Vec};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn explicit_caller_arguments_are_atomic_and_fallback_substitution_is_parallel()
{
    let executable=crate::admission::producer::Executable::check_source("type W<A,B> { unit: () }\nimpl W<a,b> { probe: () -> Integer = _ => { x: W<a,b> = W ()\ny: W<c,c> = W ()\n0 }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer,String> = W ()\nx.call",crate::decl::Declarations::new(),Vec::new(),crate::check::Options::default(),crate::admission::Limits::default(),crate::admission::ProducerLimits::default()).unwrap();
    let compiled = &executable.0;
    let tables = compiled.program.tables.borrow();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "probe")
        .unwrap();
    let body_index = compiled
        .shapes
        .iter()
        .position(|shape| {
            shape.owner
                == Some(hir::InstantiationTarget::Definition(definition))
        })
        .unwrap();
    let body = &compiled.program.bodies[body_index];
    let shape = &compiled.shapes[body_index];
    assert!(body.hidden.is_empty());
    assert_eq!(tables.definitions[definition].parameters.len(), 2);
    let a = tables.definitions[definition].parameters[0];
    let b = tables.definitions[definition].parameters[1];
    let c = *shape
        .parameters
        .iter()
        .find(|parameter| **parameter != a && **parameter != b)
        .expect("original annotation-only binder");
    let original = tables
        .instantiations
        .iter()
        .find(|record| {
            record.target == hir::InstantiationTarget::Definition(definition)
        })
        .unwrap();
    let integer = crate::value::Prelude::new(&tables).integer.unwrap();
    // Mechanical overlap uses the genuine source target and original formal
    // order, not a manufactured successful source inference or executable.
    let mut record = original.clone();
    record.bindings = Rc::new(hir::InstantiationBindings {
        parameters: vec![a, b],
        arguments: Forest(vec![
            Type::Parameter(b),
            Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            },
        ]),
    });
    let initial = || {
        Forest(
            shape
                .parameters
                .iter()
                .map(|id| {
                    if *id == c {
                        Type::Tuple(vec![Type::Parameter(a)])
                    } else {
                        Type::Parameter(*id)
                    }
                })
                .collect(),
        )
    };
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let work = typework::Work::bounded(Rc::clone(&meter));
    let mut meanings = initial();
    apply_instantiation(body, shape, &mut meanings, &record, &tables, &work)
        .unwrap();
    for (id, ty) in shape.parameters.iter().zip(&meanings.0) {
        if *id == a {
            assert!(matches!(ty,Type::Parameter(value) if *value==b));
        } else if *id == b {
            assert!(
                matches!(ty,Type::Meaning {index,arguments} if *index==integer&&arguments.is_empty())
            );
        } else {
            assert_eq!(*id, c);
            assert!(
                matches!(ty,Type::Tuple(parts) if matches!(parts.as_slice(),[Type::Parameter(value)] if *value==b))
            );
        }
    }
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    let mut meanings = initial();
    apply_instantiation(
        body,
        shape,
        &mut meanings,
        &record,
        &tables,
        &typework::Work::bounded(Rc::new(RunMeter::new(exact))),
    )
    .unwrap();
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let mut limits = exact;
        match bound {
            RunBound::Nodes => limits.nodes -= 1,
            RunBound::Edges => limits.edges -= 1,
            RunBound::Work => limits.work -= 1,
            RunBound::Members => unreachable!(),
        }
        let meter = Rc::new(RunMeter::new(limits));
        let mut meanings = initial();
        assert!(apply_instantiation(
            body,
            shape,
            &mut meanings,
            &record,
            &tables,
            &typework::Work::bounded(Rc::clone(&meter))
        )
        .is_err());
        assert_eq!(meter.exhausted(), Some(bound));
    }
}
