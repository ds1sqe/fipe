//! An independently implemented custom Host for runtime admission tests.
//! Its registered functions have observable effects; nothing accepts every
//! name. Checked runs reach it through `CheckedMachine::dispatch`; only
//! unchecked control Machines use the legacy name-mapped `dispatch` below.
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::RunMeter;
use crate::{
    admit::{
        offers::{Dispatched, HostCall, Offer, Offers, Transport},
        CheckedAccepted, CheckedSession, Executable, Limits, OfferLimits,
        ProducerLimits, RunLimits,
    },
    embed::{Outcome, Reply, Request},
    token::Span,
    value::{resource::ResourceDomain, Value},
    vm::{Fault, Machine, Stop},
};
use alloc::{format, rc::Rc, string::String, vec::Vec};

use super::{CallId, CheckedMachine};

extern crate std;
std::thread_local! {
    /// How many times `prove` began on this thread.
    pub(super) static PROOFS: core::cell::Cell<usize> =
        const { core::cell::Cell::new(0) };
    /// The only trace that a proof on this thread may make: the joined one,
    /// or the one of each call apart.
    pub(super) static ONLY: core::cell::Cell<Option<bool>> =
        const { core::cell::Cell::new(None) };
}

/// Source header shared by the producer and every set of test offers.
pub(super) const IO: &str = "pub type resource File\npub read: () -> Integer\npub write: Integer -> ()\npub open: () -> File";
pub(super) const NET: &str = "pub tcp: Integer -> Integer";
pub(super) const GEN: &str = "pub echo: a -> a";
pub(super) const RES: &str =
    "pub type resource Handle\npub pair: () -> (Handle * Integer)";
pub(super) const CB: &str = "pub give: () -> ((Integer -> Integer) * Integer)";

#[derive(Default)]
pub(super) struct Host {
    pub(super) reads: i64,
    pub(super) writes: usize,
    pub(super) tcp: usize,
    /// File-like sentinel: every byte a `write` stored.
    pub(super) file: Vec<u8>,
    pub(super) issued: Vec<Value>,
    pub(super) domain: ResourceDomain,
    /// The selector, site and arguments for each host call, in order.
    pub(super) seen: Vec<(usize, Span, Vec<Value>)>,
    /// A current Host grant: `write` refuses each effect while revoked.
    pub(super) write_revoked: bool,
    /// The callback `give` hands back.
    pub(super) callback: Option<Value>,
}

pub(super) fn declarations(
    modules: &[(&str, &str)],
) -> crate::decl::Declarations {
    let mut declarations = crate::decl::Declarations::new();
    for (name, text) in modules {
        declarations.module(name, text).unwrap();
    }
    declarations
}

pub(super) fn session(modules: &[(&str, &str)]) -> CheckedSession {
    CheckedSession::new(
        declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

pub(super) fn checked_with_source(
    source: &mut CheckedSession,
    text: &str,
) -> Executable {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}

pub(super) fn checked(source: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}

pub(super) fn line(
    source: &mut CheckedSession,
    text: &str,
) -> (Executable, CheckedAccepted) {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    (
        report.executable().unwrap().clone(),
        report.accepted().unwrap().clone(),
    )
}

/// Step to the next owed Host call.
pub(super) fn request<H, R>(owner: &mut CheckedMachine<'_, H, R>) -> Request {
    loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(request) => return request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    }
}

fn read(host: &mut Host, _: HostCall<'_>) -> Reply {
    host.reads += 1;
    Reply::Value(Ok(Value::Int(host.reads)))
}
#[allow(
    clippy::needless_pass_by_value,
    reason = "every test handler has the uniform `Handler` shape that `Entry::new` takes"
)]
fn write(host: &mut Host, call: HostCall<'_>) -> Reply {
    let [Value::Int(byte)] = call.arguments() else {
        return Reply::Value(Err(String::from("write takes one Integer")));
    };
    if host.write_revoked {
        return Reply::Value(Err(String::from("NoGrant: write")));
    }
    host.writes += 1;
    host.file.push(u8::try_from(*byte).unwrap_or(u8::MAX));
    Reply::Value(Ok(Value::Unit))
}
#[allow(
    clippy::needless_pass_by_value,
    reason = "every test handler has the uniform `Handler` shape that `Entry::new` takes"
)]
fn tcp(host: &mut Host, call: HostCall<'_>) -> Reply {
    host.tcp += 1;
    let [Value::Int(port)] = call.arguments() else {
        return Reply::Value(Err(String::from("tcp takes one Integer")));
    };
    Reply::Value(Ok(Value::Int(port + 1000)))
}
/// Issue a genuine resource from the call's original pending witness.
fn open(host: &mut Host, mut call: HostCall<'_>) -> Reply {
    let ty = match call.pending_resource_type() {
        Ok(ty) => ty,
        Err(error) => {
            return Reply::Value(Err(alloc::format!("{error:?}")));
        }
    };
    let value = host.domain.issue(&ty, Rc::from(&b"file-handle"[..]));
    host.issued.push(value.clone());
    Reply::Value(Ok(value))
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "every test handler has the uniform `Handler` shape that `Entry::new` takes"
)]
fn echo(_: &mut Host, call: HostCall<'_>) -> Reply {
    match call.arguments() {
        [value] => Reply::Value(Ok(value.clone())),
        _ => Reply::Value(Err(String::from("echo takes one value"))),
    }
}
/// Issue a resource inside a composite result, from its tuple position.
fn pair(host: &mut Host, mut call: HostCall<'_>) -> Reply {
    use crate::value::resource::ResourceStep;
    let ty = match call.pending_resource_type_at(&[ResourceStep::Tuple(0)]) {
        Ok(ty) => ty,
        Err(error) => {
            return Reply::Value(Err(alloc::format!("{error:?}")));
        }
    };
    let value = host.domain.issue(&ty, Rc::from(&b"pair-handle"[..]));
    host.issued.push(value.clone());
    Reply::Value(Ok(Value::Tuple(Rc::new(alloc::vec![
        value,
        Value::Int(42)
    ]))))
}

/// Hand back the callback the Host holds, paired with its argument 5.
fn give(host: &mut Host, _: HostCall<'_>) -> Reply {
    host.callback.clone().map_or_else(
        || Reply::Value(Err(String::from("no callback"))),
        |callback| {
            let pair = alloc::vec![callback, Value::Int(5)];
            Reply::Value(Ok(Value::Tuple(Rc::new(pair))))
        },
    )
}

type Handler = fn(&mut Host, HostCall<'_>) -> Reply;

/// Check the header independently and offer only the members in
/// `registered` with the handlers above. `alternate` replaces `read`.
pub(super) fn offers(
    modules: &[(&str, &str)],
    registered: &[&str],
    alternate: Option<Handler>,
) -> Rc<Offers<'static, Host, Reply>> {
    let checked_declarations = CheckedDeclarations::check(
        &declarations(modules),
        &[],
        Limits::default(),
    )
    .unwrap();
    let offer_rows = registered
        .iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == *name)
                .unwrap();
            let (transport, handler): (Transport, Handler) = match *name {
                "read" => (Transport::Scalar, alternate.unwrap_or(read)),
                "write" => (Transport::Scalar, write),
                "tcp" => (Transport::Scalar, tcp),
                "open" => (Transport::Value, open),
                "echo" => (Transport::Scalar, echo),
                "pair" => (Transport::Value, pair),
                "give" => (Transport::Value, give),
                other => panic!("no handler implements {other}"),
            };
            // The handler captures a record of what dispatch passed to it.
            Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                transport,
                move |host: &mut Host, call| {
                    let seen = (
                        call.selector(),
                        call.site(),
                        call.arguments().to_vec(),
                    );
                    host.seen.push(seen);
                    handler(host, call)
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

/// Select an offer by member name and invoke its handler for an unchecked
/// control machine's owed call. Checked runs never use this. The pending
/// projection borrows the frozen expectation and charges no VM fuel.
pub(super) fn dispatch(
    offers: &Offers<'_, Host, Reply>,
    host: &mut Host,
    machine: &Machine,
    request: &Request,
) -> Reply {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("custom Host serves calls only")
    };
    let program = machine.program().unwrap();
    let label = program.tables.borrow().declarations[*declaration]
        .label
        .clone();
    let meter = RunMeter::new(RunLimits::default());
    let selector = offers
        .checked_declarations()
        .members()
        .iter()
        .position(|source| source.member.name == label)
        .expect("declared member");
    let offer = offers
        .offer(selector, &meter)
        .unwrap()
        .expect("registered member");
    // Only checked installs record the call's instantiated shape.
    let unknown = crate::hir::Type::Unit;
    let (parameters, result, meanings) = crate::admit::machine::pending_shape(
        machine,
    )
    .unwrap_or((&[], &unknown, &[]));
    let mut project = |path: &[crate::value::resource::ResourceStep]| {
        if path.is_empty() {
            machine.pending_resource_type()
        } else {
            crate::admit::machine::pending_projection(
                machine,
                path,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
        }
    };
    offer.invoke(
        host,
        HostCall {
            declaration: *declaration,
            selector,
            site: crate::token::Span::default(),
            namespace: 0,
            tables: &program.tables.borrow(),
            arguments,
            environment,
            parameters,
            result,
            meanings,
            project: &mut project,
        },
    )
}

/// Step a begun run to its end, serving every request through `offers`.
pub(super) fn drive(
    machine: &mut Machine,
    offers: &Offers<'_, Host, Reply>,
    host: &mut Host,
) -> (Result<Value, Fault>, u64) {
    loop {
        match machine.next_stop() {
            Stop::Request(request) => {
                let reply = dispatch(offers, host, machine, &request);
                machine.answer(reply);
            }
            Stop::Done(result) => return (result, machine.charged()),
            Stop::Before(_) | Stop::After(..) => (),
        }
    }
}

/// Answer a dispatched call through the checked `answer`.
pub(super) fn answered<H>(
    owner: &mut CheckedMachine<'_, H, Reply>,
    dispatched: Dispatched<Reply>,
) {
    let (call, reply) = dispatched.into_parts();
    owner.answer(&call, reply, RunLimits::default()).unwrap();
}

/// Step a begun checked run to its end: every request goes through
/// `next_stop`, checked `dispatch` and checked `answer`.
pub(super) fn drive_checked(
    owner: &mut CheckedMachine<'_, Host, Reply>,
    host: &mut Host,
) -> (Result<Value, Fault>, u64) {
    loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(_) => {
                let dispatched =
                    owner.dispatch(host, RunLimits::default()).unwrap();
                answered(owner, dispatched);
            }
            Stop::Done(result) => return (result, owner.machine.charged()),
            Stop::Before(_) | Stop::After(..) => (),
        }
    }
}

pub(super) mod checked_run {
    use super::*;

    type Owner = CheckedMachine<'static, Host, Reply>;
    type Run = Outcome<Result<Value, Fault>>;

    pub(in super::super) fn dispatch(
        owner: &mut Owner,
        host: &mut Host,
    ) -> (CallId, Reply) {
        owner
            .dispatch(host, RunLimits::default())
            .unwrap()
            .into_parts()
    }

    /// Serve every request of a checked run that stopped at `outcome`.
    pub(in super::super) fn finish(
        owner: &mut Owner,
        host: &mut Host,
        mut outcome: Run,
    ) -> Run {
        while let Outcome::Request(_) = outcome {
            let (call, reply) = dispatch(owner, host);
            outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
        }
        outcome
    }

    /// The whole legacy Machine, the owed call and the installed run.
    pub(in super::super) fn state(
        owner: &Owner,
    ) -> (String, Option<Request>, bool, Option<u64>) {
        (
            format!("{:?}", owner.machine),
            owner.owed.as_ref().map(|owed| owed.request.clone()),
            owner.owed.as_ref().is_some_and(|owed| owed.dispatched),
            owner.installed.as_ref().map(|installed| installed.run),
        )
    }
}
