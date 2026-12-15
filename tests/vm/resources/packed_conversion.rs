//! Issuing a fresh resource through a packed converter.
use super::*;

const PACKED_CONVERTER_CALIBRATION_HOST: &str = r"pub type resource Rd<T>
pub seed: Rd<Integer>
pub make: () -> (Rd<Integer> | String)
";

const PACKED_CONVERTER_CALIBRATION_SEED: &str = r"use csv
csv.seed
";

const PACKED_CONVERTER_CALIBRATION_FACTORY: &str = r"use csv
csv.make ()
";

fn packed_converter_calibration_programs() -> [fipe::mir::Program; 3] {
    let mut host = Declarations::new();
    host.module("csv", PACKED_CONVERTER_CALIBRATION_HOST)
        .unwrap();
    let mut session = fipe::session::Session::new(host);
    [
        PACKED_CONVERTER_CALIBRATION_SOURCE,
        PACKED_CONVERTER_CALIBRATION_SEED,
        PACKED_CONVERTER_CALIBRATION_FACTORY,
    ]
    .map(|source| {
        let Outcome::Done(report) = session.line(source) else {
            panic!("calibration cannot load files");
        };
        assert!(
            report.diagnostics.is_empty(),
            "{source}: {:?}",
            report.diagnostics
        );
        assert!(report.accepted.is_some());
        check::program(report.unit.as_ref().unwrap())
    })
}

fn packed_converter_calibration_result(
    program: &fipe::mir::Program,
    request: &fipe::embed::Request,
    label: &str,
) -> fipe::hir::Type {
    let fipe::embed::Request::Call { declaration, .. } = request else {
        panic!("expected {label} call");
    };
    let tables = program.tables.borrow();
    let declared = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declared.namespace], "csv");
    assert_eq!(declared.label, label);
    if label == "make" {
        let fipe::hir::Type::Function { result, .. } = &declared.ty else {
            panic!("make declaration is a function");
        };
        result.as_ref().clone()
    } else {
        declared.ty.clone()
    }
}

fn packed_converter_calibration_new_entry(
    witness: &ResourceType,
    rows: &mut Vec<Vec<Vec<String>>>,
) -> Value {
    assert!(rows.is_empty(), "no preissued alias or entry");
    rows.push(vec![vec!["new converter private payload".into()]]);
    ResourceDomain::new()
        .issue(witness, Rc::from(&b"packed-converter-new-entry"[..]))
}

fn packed_converter_calibration_witness(
    seed: &fipe::mir::Program,
    expected: &fipe::hir::Type,
) -> ResourceType {
    let mut calibration = Machine::new(None);
    let Outcome::Request(request) = calibration.run(seed) else {
        panic!("direct witness calibration request");
    };
    let input = packed_converter_calibration_result(seed, &request, "seed");
    assert_eq!(&input, expected);
    let witness = calibration.pending_resource_type().unwrap();
    assert_eq!(
        ResourceType::registered(&seed.tables.borrow(), "csv", "Rd"),
        Err(ResourceError::NotMonomorphic)
    );
    assert!(calibration.abandon());
    witness
}

#[test]
fn resource_packed_converter_calibration_uses_a_new_entry() {
    let [converter, seed, factory] = packed_converter_calibration_programs();
    assert!(Rc::ptr_eq(&converter.tables, &seed.tables));
    assert!(Rc::ptr_eq(&converter.tables, &factory.tables));
    let input = packed_converter_calibration_input(&converter);
    let mut rows = Vec::new();
    let witness = packed_converter_calibration_witness(&seed, &input);
    assert!(rows.is_empty());
    let mut awaiting = Machine::new(None);
    let Outcome::Request(request) = awaiting.run(&factory) else {
        panic!("composite factory request");
    };
    let expected =
        packed_converter_calibration_result(&factory, &request, "make");
    assert!(
        matches!(&expected, fipe::hir::Type::Packed(parts) if parts.len() == 2 && parts.contains(&input)),
        "actual Packed alternatives: {expected:?}"
    );
    assert_eq!(
        awaiting.pending_resource_type(),
        Err(ResourceError::NotResourceResult)
    );
    assert!(
        rows.is_empty(),
        "nothing acquired before pending composite call"
    );
    eprintln!("converter calibration: input={input:?}, factory expected={expected:?}, entries_before={}", rows.len());
    let frozen_meanings = factory.tables.borrow().meanings.clone();
    // Calibration exception only: full projection replaces this direct witness.
    let fresh = packed_converter_calibration_new_entry(&witness, &mut rows);
    assert_eq!(rows.len(), 1);
    let packed = packed_converter_calibration_wrap(
        &converter, &factory, &input, &expected, &fresh,
    );
    assert_eq!(
        factory.tables.borrow().meanings,
        frozen_meanings,
        "no nominal declarations/layouts introduced after capture"
    );
    let outcome = awaiting
        .reply(&factory, Reply::Value(Ok(Value::Packed(packed.clone()))));
    let Outcome::Done(Ok(Value::Packed(returned))) = outcome else {
        panic!("frozen actual reply admission: {outcome:?}");
    };
    assert!(Rc::ptr_eq(&returned, &packed));
    assert_eq!(returned.value(), &fresh);
    assert_eq!(
        rows,
        vec![vec![vec!["new converter private payload".to_owned()]]]
    );
    assert!(awaiting.charged() > 0);
    eprintln!(
        "fresh checked Packed accepted: entries={}, factory_charged={}",
        rows.len(),
        awaiting.charged()
    );
}
