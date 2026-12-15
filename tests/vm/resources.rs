//! Genuine references enter through checked Host result types, never data values.
use super::{check, lex, parse, Declarations, Machine, Outcome, Value};
use fipe::{
    embed::Reply,
    hir,
    value::resource::{ResourceDomain, ResourceError, ResourceType},
};
use std::rc::Rc;

fn program(declarations: &str, source: &str) -> fipe::mir::Program {
    let mut host = Declarations::new();
    host.module("csv", declarations).unwrap();
    let module = parse(lex(source)).unwrap();
    check::program(
        &check::check(&module, &host, &[], check::Options::default()).unwrap(),
    )
}

fn session_program(
    session: &mut fipe::session::Session,
    source: &str,
) -> fipe::mir::Program {
    let Outcome::Done(report) = session.line(source) else {
        panic!("checked line")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    check::program(report.unit.as_ref().expect("checked unit"))
}

fn next_protocol_stop(machine: &mut Machine) -> fipe::vm::Stop {
    loop {
        match machine.next_stop() {
            fipe::vm::Stop::Before(_) | fipe::vm::Stop::After(_, _) => {}
            stop => return stop,
        }
    }
}

const PACKED_CONVERTER_CALIBRATION_SOURCE: &str = r"use csv
wrap: csv.Rd<Integer> -> (csv.Rd<Integer> | String) = x => x
wrap
";

fn packed_converter_calibration_wrap(
    converter: &fipe::mir::Program,
    factory: &fipe::mir::Program,
    input: &fipe::hir::Type,
    expected: &fipe::hir::Type,
    fresh: &Value,
) -> Rc<fipe::value::Packed> {
    assert!(fipe::value::Packed::from_data(
        input.clone(),
        expected.clone(),
        fresh
    )
    .is_none());
    let mut wrapping = Machine::new(None);
    let outcome = wrapping.run_with_input(converter, fresh.clone()).unwrap();
    let Outcome::Done(Ok(Value::Packed(packed))) = outcome else {
        panic!("converter must admit input and produce checked Packed without a Host request: {outcome:?}");
    };
    assert!(Rc::ptr_eq(
        &wrapping.program().unwrap().tables,
        &factory.tables
    ));
    assert_eq!(packed.source_type(), input);
    assert_eq!(packed.target_type(), expected);
    let Value::Resource(original) = fresh else {
        panic!("genuine new resource");
    };
    assert!(
        matches!(packed.value(), Value::Resource(value) if Rc::ptr_eq(value, original))
    );
    assert!(wrapping.charged() > 0);
    packed
}

fn packed_converter_calibration_input(
    converter: &fipe::mir::Program,
) -> fipe::hir::Type {
    use fipe::{
        hir::Type,
        mir::{Rvalue, Statement},
    };
    let input = fipe::vm::input_spot(converter).unwrap();
    {
        let tables = converter.tables.borrow();
        let Type::Meaning { index, arguments } = &input else {
            panic!("nominal resource input");
        };
        assert_eq!(tables.meanings[*index].label, "Rd");
        assert_eq!(tables.namespaces[tables.meanings[*index].namespace], "csv");
        let [Type::Meaning { index, arguments }] = arguments.as_slice() else {
            panic!("actual Integer argument");
        };
        assert_eq!(tables.meanings[*index].label, "Integer");
        assert!(arguments.is_empty());
    }
    assert!(
        converter
            .bodies
            .iter()
            .any(|body| body.blocks.iter().any(|block| block
                .statements
                .iter()
                .any(|statement| matches!(
                    statement,
                    Statement::Assign(_, Rvalue::Pack { .. })
                )))),
        "checked converter must actually pack"
    );
    input
}
fn projection_request(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    label: &str,
) {
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.run(program)
    else {
        panic!("pending {label}");
    };
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    assert_eq!(tables.declarations[declaration].label, label);
    assert_eq!(
        tables.namespaces[tables.declarations[declaration].namespace],
        "csv"
    );
}
fn projection_record(
    meaning: usize,
    constructor: usize,
    fields: Vec<Value>,
) -> Value {
    Value::Record(Rc::new(fipe::value::Record {
        meaning,
        constructor,
        fields,
    }))
}

#[path = "resources/calls.rs"]
mod calls;
#[path = "resources/data.rs"]
mod data;
#[path = "resources/declared_members.rs"]
mod declared_members;
#[path = "resources/identity.rs"]
mod identity;
#[path = "resources/packed_contracts.rs"]
mod packed_contracts;
#[path = "resources/packed_conversion.rs"]
mod packed_conversion;
#[path = "resources/packed_echo.rs"]
mod packed_echo;
#[path = "resources/packed_members.rs"]
mod packed_members;
#[path = "resources/projection.rs"]
mod projection;
#[path = "resources/recursive_replies.rs"]
mod recursive_replies;
#[path = "resources/sessions.rs"]
mod sessions;
#[path = "resources/type_demand.rs"]
mod type_demand;
#[path = "resources/written_members.rs"]
mod written_members;
