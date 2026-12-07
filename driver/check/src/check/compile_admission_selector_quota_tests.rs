extern crate std;
use crate::{
    compile::Lowering,
    hir::{self, owned::Forest},
    meter::{RunBound, RunLimits, RunMeter},
};
use alloc::{boxed::Box, rc::Rc, vec};

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn genuine_generic_rows_keep_forward_bindings_and_quota_boundaries() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type resource R<A, B>\npub left: R<Integer, String>\npub other: R<Integer, Integer>\nimpl R<a, b>: Eq { eq: Self -> (self: Self) -> Bool }").unwrap();
    let module = crate::parse::parse(crate::lex::lex("use host\nsame = x y => x == y\n(same host.left host.left, same host.other host.other)")).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let member = tables
        .dispatch
        .iter()
        .position(|member| member.label == "eq")
        .unwrap();
    let receiver = &tables
        .declarations
        .iter()
        .find(|entry| entry.label == "left")
        .unwrap()
        .ty;
    let other = &tables
        .declarations
        .iter()
        .find(|entry| entry.label == "other")
        .unwrap()
        .ty;
    let expected =
        crate::mir::dispatch::select(&tables, member, receiver, Some(receiver))
            .unwrap();
    let row = &tables.dispatch[member].rows[expected.row];
    let hir::Type::Meaning {
        arguments: pattern, ..
    } = &row.receiver
    else {
        panic!("original R receiver")
    };
    let hir::Type::Meaning {
        arguments: actual, ..
    } = receiver
    else {
        panic!("actual R receiver")
    };
    assert_eq!(expected.bindings.len(), 2);
    for (index, (parameter, ty)) in expected.bindings.iter().enumerate() {
        assert!(
            matches!(pattern[index], hir::Type::Parameter(id) if id == *parameter)
        );
        assert_eq!(ty, &actual[index]);
    }
    let before = (
        tables.resource_cache.len(),
        crate::typed::contract::host::HostTables::read(&tables.host)
            .rows
            .len(),
        tables.dispatch[member].rows.len(),
    );
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let selected = crate::mir::dispatch::select_with_meter(
        &tables,
        member,
        receiver,
        Some(receiver),
        Some(&meter),
    )
    .unwrap()
    .unwrap();
    assert_eq!(selected, expected);
    let charges = meter.charges();
    let exact = RunLimits {
        nodes: charges.nodes,
        edges: charges.edges,
        members: charges.members,
        work: charges.work,
    };
    assert_eq!(
        crate::mir::dispatch::select_with_meter(
            &tables,
            member,
            receiver,
            Some(receiver),
            Some(&Rc::new(RunMeter::new(exact)))
        )
        .unwrap()
        .unwrap(),
        expected
    );
    for (limits, bound) in [
        (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
        (
            RunLimits {
                nodes: exact.nodes - 1,
                ..exact
            },
            RunBound::Nodes,
        ),
        (RunLimits { edges: 0, ..exact }, RunBound::Edges),
        (
            RunLimits {
                edges: exact.edges - 1,
                ..exact
            },
            RunBound::Edges,
        ),
        (RunLimits { work: 0, ..exact }, RunBound::Work),
        (
            RunLimits {
                work: exact.work - 1,
                ..exact
            },
            RunBound::Work,
        ),
    ] {
        assert!(
            matches!(crate::mir::dispatch::select_with_meter(&tables, member, receiver, Some(receiver), Some(&Rc::new(RunMeter::new(limits)))), Err(actual) if actual == bound)
        );
        assert_eq!(
            (
                tables.resource_cache.len(),
                crate::typed::contract::host::HostTables::read(&tables.host)
                    .rows
                    .len(),
                tables.dispatch[member].rows.len()
            ),
            before
        );
    }
    assert!(crate::mir::dispatch::select_with_meter(
        &tables,
        member,
        receiver,
        Some(other),
        Some(&Rc::new(RunMeter::new(RunLimits::default())))
    )
    .unwrap()
    .is_none());
    assert_eq!(
        crate::mir::dispatch::select_with_meter(
            &tables,
            member,
            receiver,
            Some(receiver),
            Some(&Rc::new(RunMeter::new(RunLimits::default())))
        )
        .unwrap()
        .unwrap(),
        expected
    );
}

#[test]
fn signature_result_refusal_keeps_already_copied_parameter_owned() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub f: (Integer * String) -> (Integer * String)")
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex("host.f")).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let signature = &tables
        .declarations
        .iter()
        .find(|entry| entry.label == "f")
        .unwrap()
        .ty;
    let hir::Type::Function { parameter, .. } = signature else {
        panic!("actual callable")
    };
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let stored = crate::compile::stored(&tables, false, Some(&meter)).unwrap();
    let lowering =
        Lowering::new(&tables, stored, Some(Rc::clone(&meter))).unwrap();
    drop(Forest(vec![lowering.copied_type(parameter).unwrap()]));
    let prefix = meter.charges().nodes;
    let meter = Rc::new(RunMeter::new(RunLimits {
        nodes: prefix,
        ..RunLimits::default()
    }));
    let stored = crate::compile::stored(&tables, false, Some(&meter)).unwrap();
    let lowering =
        Lowering::new(&tables, stored, Some(Rc::clone(&meter))).unwrap();
    assert!(matches!(
        lowering.signature(signature, 1),
        Err(RunBound::Nodes)
    ));
    assert_eq!(
        meter.charges().nodes,
        prefix,
        "entire original parameter copied before result refusal"
    );
}

#[test]
fn failed_partial_rows_and_replaced_candidates_drop_deep_bindings_iteratively()
{
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            // Selector cleanup stress only; these synthetic rows are never published/run.
            let mut ty = hir::Type::Unit;
            for _ in 0..20_000 {
                ty = hir::Type::Not(Box::new(ty));
            }
            let ty = Forest(vec![ty]);
            let mut tables = hir::Tables::default();
            let row = |parameter, argument, target| hir::DispatchRow {
                input_contract: None,
                ty: hir::Type::Unit,
                declared_arity: Some(2),
                receiver: hir::Type::Parameter(parameter),
                receiver_spot: Some(1),
                argument: Some(argument),
                target,
            };
            tables.dispatch.push(hir::Dispatch {
                label: "cleanup-only".into(),
                rows: vec![
                    row(0, hir::Type::Unit, hir::Implementation::Declared(0)),
                    row(
                        1,
                        hir::Type::Number(0_u64.into()),
                        hir::Implementation::Declared(1),
                    ),
                    row(
                        2,
                        hir::Type::Number(0_u64.into()),
                        hir::Implementation::Field(0),
                    ),
                ],
            });
            let selected = crate::mir::dispatch::select_with_meter(
                &tables,
                0,
                &ty.0[0],
                Some(&hir::Type::Number(0_u64.into())),
                Some(&Rc::new(RunMeter::new(RunLimits::default()))),
            )
            .unwrap()
            .unwrap();
            assert_eq!(selected.row, 2, "original field precedence");
            assert_eq!(selected.bindings[0].0, 2);
            drop(selected);
            assert!(matches!(
                crate::mir::dispatch::select_with_meter(
                    &tables,
                    0,
                    &ty.0[0],
                    Some(&hir::Type::Number(0_u64.into())),
                    Some(&Rc::new(RunMeter::new(RunLimits {
                        nodes: 30_000,
                        ..RunLimits::default()
                    })))
                ),
                Err(RunBound::Nodes)
            ));
        })
        .unwrap()
        .join()
        .unwrap();
}
