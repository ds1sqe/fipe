use crate::{
    compile::Lowering,
    hir,
    meter::{RunBound, RunLimits, RunMeter},
    value::{Packed, Value},
};
use alloc::{rc::Rc, vec, vec::Vec};

#[test]
fn genuine_prepared_nested_and_packed_constants_keep_quota_boundaries() {
    for (source, packed) in [
            ("xs: Vec<Vec<Integer>> = [[1, 2], []]\nCompile ((7, \"é\"), xs)", false),
            ("type Key where self.inspect: Integer\ntype A: Key { n: Integer }\nimpl A: Key { inspect = self => self.n }\nf: Key -> Key = x => x\nCompile (f (A 7))", true),
        ] {
            let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit = crate::check::check(&module, &crate::decl::Declarations::new(), &[], crate::check::Options::default()).unwrap();
            let tables = unit.tables();
            let constant = tables.prepared.values().find(|constant| if packed { matches!(constant, hir::Constant::Packed { .. }) } else { matches!(constant, hir::Constant::Tuple(parts) if matches!(parts.first(), Some(hir::Constant::Tuple(_)))) }).expect("genuine compile-prepared container");
            let expected = crate::compile::constant_value(constant, None).unwrap();
            assert_eq!(matches!(expected, Value::Packed(_)), packed);
            if packed {
                let Value::Packed(value) = &expected else { unreachable!() };
                let Value::Record(payload) = value.value() else { panic!("original A payload") };
                assert_eq!(tables.meanings[payload.meaning].label, "A");
                assert_eq!(payload.fields, vec![Value::Int(7)]);
                assert!(value.association().is_none());
                let hir::Constant::Packed { source, target, .. } = constant else { unreachable!() };
                assert_eq!(value.source_type(), source.as_type());
                assert_eq!(value.target_type(), target.as_type());
                let hir::Type::Meaning { index, .. } = value.source_type() else { panic!("original source meaning") };
                assert_eq!(tables.meanings[*index].label, "A");
            } else {
                let expected_tuple = Value::Tuple(Rc::new(vec![Value::Tuple(Rc::new(vec![Value::Int(7), Value::text("é")])), Value::seq(vec![Value::seq(vec![Value::Int(1), Value::Int(2)]), Value::seq(Vec::new())])]));
                assert_eq!(expected, expected_tuple);
            }
            let count = tables.prepared.len();
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let actual = crate::compile::constant_value(constant, Some(&meter)).unwrap();
            assert_eq!(actual, expected);
            if let (Value::Packed(actual), hir::Constant::Packed { source, target, .. }) = (&actual, constant) {
                let (actual_source, actual_target) = actual.roots();
                assert!(Rc::ptr_eq(&actual_source, source) && Rc::ptr_eq(&actual_target, target));
                assert!(actual.association().is_none());
            }
            let charges = meter.charges();
            let exact = RunLimits { nodes: charges.nodes, edges: charges.edges, members: charges.members, work: charges.work };
            assert_eq!(crate::compile::constant_value(constant, Some(&Rc::new(RunMeter::new(exact)))).unwrap(), expected);
            for (limits, bound) in [
                (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
                (RunLimits { nodes: exact.nodes - 1, ..exact }, RunBound::Nodes),
                (RunLimits { edges: 0, ..exact }, RunBound::Edges),
                (RunLimits { edges: exact.edges - 1, ..exact }, RunBound::Edges),
                (RunLimits { work: 0, ..exact }, RunBound::Work),
                (RunLimits { work: exact.work - 1, ..exact }, RunBound::Work),
            ] {
                assert!(matches!(crate::compile::constant_value(constant, Some(&Rc::new(RunMeter::new(limits)))), Err(actual) if actual == bound));
                assert_eq!(tables.prepared.len(), count);
            }
            assert_eq!(crate::compile::constant_value(constant, Some(&Rc::new(RunMeter::new(RunLimits::default())))).unwrap(), expected);
        }
}

#[test]
fn wide_constant_enqueue_refuses_work_before_extending_children() {
    let constant =
        crate::value::copy::tables::Constants(vec![hir::Constant::Tuple(
            vec![hir::Constant::Unit; 20_000],
        )]);
    let meter = Rc::new(RunMeter::new(RunLimits {
        work: 2,
        ..RunLimits::default()
    }));
    assert!(matches!(
        crate::compile::constant_value(&constant.0[0], Some(&meter)),
        Err(RunBound::Work)
    ));
    assert_eq!(
        meter.charges().edges,
        2,
        "only root scratch/read admitted before wide enqueue"
    );
}

#[test]
fn dedup_retains_root_float_bits_nested_equality_first_match_and_packed_policy()
{
    let module = crate::parse::parse(crate::lex::lex("()")).unwrap();
    let unit = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let stored = crate::compile::stored(&tables, false, Some(&meter)).unwrap();
    let mut lowering = Lowering::new(&tables, stored, Some(meter)).unwrap();
    let positive = lowering.constant(Value::F64(0.0)).unwrap();
    let negative = lowering.constant(Value::F64(-0.0)).unwrap();
    assert_ne!(positive, negative);
    assert_eq!(lowering.constant(Value::F64(0.0)).unwrap(), positive);
    let tuple = |n| Value::Tuple(Rc::new(vec![Value::F64(n)]));
    let first = lowering.constant(tuple(0.0)).unwrap();
    assert_eq!(lowering.constant(tuple(-0.0)).unwrap(), first);
    assert_eq!(lowering.constant(tuple(0.0)).unwrap(), first);
    let packed = || {
        Value::Packed(Rc::new(
            Packed::from_data(hir::Type::Unit, hir::Type::Unit, &Value::Int(7))
                .unwrap(),
        ))
    };
    let first = lowering.constant(packed()).unwrap();
    assert_ne!(lowering.constant(packed()).unwrap(), first);
    let first = lowering
        .constant(Value::Tuple(Rc::new(vec![packed()])))
        .unwrap();
    assert_ne!(
        lowering
            .constant(Value::Tuple(Rc::new(vec![packed()])))
            .unwrap(),
        first
    );
}

#[test]
fn shared_packed_constructor_rejects_a_genuine_issued_resource() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub type resource Handle\npub value: Handle")
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex("host.value")).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let resource = crate::value::resource::ResourceType::registered(
        &unit.tables(),
        "host",
        "Handle",
    )
    .unwrap();
    let value = crate::value::resource::ResourceDomain::new()
        .issue(&resource, Rc::from(&b"issued"[..]));
    let source = Rc::new(crate::hir::owned::Meaning::new(hir::Type::Unit));
    let target = Rc::new(crate::hir::owned::Meaning::new(hir::Type::Unit));
    assert!(
        Packed::data_roots(Rc::clone(&source), Rc::clone(&target), &value)
            .is_none()
    );
    let meter = RunMeter::new(RunLimits::default());
    let result = Packed::data_roots_with(source, target, &value, |value| {
        crate::value::resource::bounded_data_only(
            value,
            &mut |_, amount| meter.work(amount),
            false,
        )
    });
    assert!(result.unwrap().is_none());
    assert!(meter.charges().work > 0);
}
