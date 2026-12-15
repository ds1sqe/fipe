//! Transfer through authenticated public owners with per-thread offers.

use fipe_admit::admit::{
    CheckedMachine, CheckedSession, Executable, HostCall, ImportFailure,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunBound, RunError,
    RunLimits, TransferBound, TransferError, TransferLimits, TransferPacket,
    Transport,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host_contract::CheckedDeclarations;
use fipe_semantic::decl::Declarations;
use fipe_value::value::{self, Value};
use fipe_vm::vm;
use std::{cell::Cell, rc::Rc};

fn offers() -> Rc<Offers<'static, (), ()>> {
    let checked_declarations = CheckedDeclarations::check(
        &Declarations::new(),
        &[],
        Limits::default(),
    )
    .unwrap();
    Rc::new(
        Offers::new(checked_declarations, Vec::new(), OfferLimits::default())
            .unwrap(),
    )
}

fn session() -> CheckedSession {
    CheckedSession::new(
        Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn code(session: &mut CheckedSession, source: &str) -> Executable {
    let Outcome::Done(report) = session.line(source) else {
        panic!("no files")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{source}: {:?}",
        report.diagnostics()
    );
    report.into_executable().expect("checked source")
}

fn unwrap_import<T>(result: Result<T, ImportFailure>) -> T {
    result.unwrap_or_else(|error| {
        panic!("import refused: {:?}", error.into_parts().1)
    })
}

fn tracing_offers() -> Rc<Offers<'static, Vec<i64>, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        &header("pub echo: Integer -> Integer"),
        &[],
        Limits::default(),
    )
    .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|member| member.member.name == "echo")
        .unwrap();
    let offer = Offer::new(
        checked_declarations.declaration(selector).unwrap(),
        Transport::Value,
        |host: &mut Vec<i64>, call: HostCall<'_>| {
            let [Value::Int(value)] = call.arguments() else {
                panic!("checked integer")
            };
            host.push(*value);
            Reply::Value(Ok(Value::Int(*value)))
        },
    );
    Rc::new(
        Offers::new(checked_declarations, vec![offer], OfferLimits::default())
            .unwrap(),
    )
}

fn finish_trace(
    machine: &mut CheckedMachine<'_, Vec<i64>, Reply>,
    host: &mut Vec<i64>,
    mut outcome: Outcome<Result<Value, vm::Fault>>,
) -> Value {
    loop {
        match outcome {
            Outcome::Done(value) => return value.unwrap(),
            Outcome::Request(_) => {
                let (call, reply) = machine
                    .dispatch(host, RunLimits::default())
                    .unwrap()
                    .into_parts();
                outcome =
                    machine.reply(&call, reply, RunLimits::default()).unwrap();
            }
        }
    }
}

#[test]
fn measured_standard_word_count_roundtrips_at_default_limits() {
    // Exact namespaces/order from the Standard host's SOURCES, including the
    // original declarations even though this callable uses only Prelude code.
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../decl/commands.fipe"))
        .unwrap();
    for (name, text) in [
        ("fs", include_str!("../decl/fs.fipe")),
        ("sys", include_str!("../decl/sys.fipe")),
        ("cli", include_str!("../decl/cli.fipe")),
        ("text", include_str!("../decl/text.fipe")),
    ] {
        declarations.module(name, text).unwrap();
    }
    let report = Executable::check_script(
        include_str!("../../../../Documentation/dogfood/wc.fipe"),
        "",
        Vec::new(),
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let offers = Rc::new(
        Offers::<(), ()>::new(
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap(),
            Vec::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
    let value = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    assert!(matches!(value, Outcome::Done(Ok(Value::Function(_)))));
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let (mut destination, root) = unwrap_import(CheckedMachine::import(
        packet,
        offers,
        None,
        TransferLimits::default(),
    ));
    assert!(matches!(destination.run_root(
        &root, Some(Value::text("one two\nthree\n")), RunLimits::default(),
    ).unwrap(), Outcome::Done(Ok(Value::Text(text))) if &*text == "2 3 14"));
}

fn header(signature: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("io", signature).unwrap();
    declarations
}

fn counting_offers(
    signature: &str,
    bound: bool,
    calls: Rc<Cell<usize>>,
) -> Rc<Offers<'static, (), Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(signature), &[], Limits::default())
            .unwrap();
    let offer_rows = if bound {
        let selector = checked_declarations
            .members()
            .iter()
            .position(|member| member.member.name == "echo")
            .unwrap();
        vec![Offer::new(
            checked_declarations.declaration(selector).unwrap(),
            Transport::Value,
            move |&mut (), call: HostCall<'_>| {
                calls.set(calls.get() + 1);
                Reply::Value(Ok(call.arguments()[0].clone()))
            },
        )]
    } else {
        Vec::new()
    };
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

#[path = "admission_transfer/captures.rs"]
mod captures;
#[path = "admission_transfer/packets.rs"]
mod packets;
#[path = "admission_transfer/quotas.rs"]
mod quotas;
#[path = "admission_transfer/recursion.rs"]
mod recursion;
#[path = "admission_transfer/retained.rs"]
mod retained;
#[path = "admission_transfer/roots.rs"]
mod roots;
#[path = "admission_transfer/source.rs"]
mod source;
