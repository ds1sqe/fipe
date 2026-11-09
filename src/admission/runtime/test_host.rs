//! An independently implemented custom Host for runtime admission tests.
//! Its registered functions have observable effects; nothing accepts every
//! name. Checked runs reach it through `CheckedMachine::dispatch`; only
//! unchecked control Machines use the legacy name-mapped `dispatch` below.
use crate::{
    admission::{
        profile::{Dispatched, Entry, Invocation, Profile, Transport},
        Interface, Limits, ProfileLimits, RunLimits, RunMeter,
    },
    embed::{Reply, Request},
    token::Span,
    value::{resource::ResourceDomain, Value},
    vm::{Fault, Machine, Stop},
};
use alloc::{rc::Rc, string::String, vec::Vec};

use super::CheckedMachine;

/// Source header shared by the producer and every test profile.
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
    /// Every invocation's selector, site and actual arguments, in order.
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

fn read(host: &mut Host, _: Invocation<'_>) -> Reply {
    host.reads += 1;
    Reply::Value(Ok(Value::Int(host.reads)))
}
#[allow(
    clippy::needless_pass_by_value,
    reason = "every test handler has the uniform `Handler` shape that `Entry::new` takes"
)]
fn write(host: &mut Host, call: Invocation<'_>) -> Reply {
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
fn tcp(host: &mut Host, call: Invocation<'_>) -> Reply {
    host.tcp += 1;
    let [Value::Int(port)] = call.arguments() else {
        return Reply::Value(Err(String::from("tcp takes one Integer")));
    };
    Reply::Value(Ok(Value::Int(port + 1000)))
}
/// Issue a genuine resource from the call's original pending witness.
fn open(host: &mut Host, mut call: Invocation<'_>) -> Reply {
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
fn echo(_: &mut Host, call: Invocation<'_>) -> Reply {
    match call.arguments() {
        [value] => Reply::Value(Ok(value.clone())),
        _ => Reply::Value(Err(String::from("echo takes one value"))),
    }
}
/// Issue a resource inside a composite result, from its tuple position.
fn pair(host: &mut Host, mut call: Invocation<'_>) -> Reply {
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
fn give(host: &mut Host, _: Invocation<'_>) -> Reply {
    host.callback.clone().map_or_else(
        || Reply::Value(Err(String::from("no callback"))),
        |callback| {
            let pair = alloc::vec![callback, Value::Int(5)];
            Reply::Value(Ok(Value::Tuple(Rc::new(pair))))
        },
    )
}

type Handler = fn(&mut Host, Invocation<'_>) -> Reply;

/// A profile over its own independently checked header, registering only
/// `registered` with the real handlers above (`alternate` replaces `read`).
pub(super) fn profile(
    modules: &[(&str, &str)],
    registered: &[&str],
    alternate: Option<Handler>,
) -> Rc<Profile<'static, Host, Reply>> {
    let interface =
        Interface::check(&declarations(modules), &[], Limits::default())
            .unwrap();
    let entries = registered
        .iter()
        .map(|name| {
            let selector = interface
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
            // A capturing closure entry: it records what dispatch handed it.
            Entry::new(
                interface.provider(selector).unwrap(),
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
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

/// Invoke the profile entry for an unchecked control Machine's owed call, by
/// member name. Checked runs never use this. The pending projection borrows
/// the frozen expectation; it never charges VM fuel.
pub(super) fn dispatch(
    profile: &Profile<'_, Host, Reply>,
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
    let selector = profile
        .interface()
        .members()
        .iter()
        .position(|source| source.member.name == label)
        .expect("declared member");
    let entry = profile
        .entry(selector, &meter)
        .unwrap()
        .expect("registered member");
    // Only checked installs record the call's instantiated shape.
    let unknown = crate::ir::Type::Unit;
    let (parameters, result, meanings) = crate::vm::admission::pending_shape(
        machine,
    )
    .unwrap_or((&[], &unknown, &[]));
    let mut project = |path: &[crate::value::resource::ResourceStep]| {
        if path.is_empty() {
            machine.pending_resource_type()
        } else {
            crate::vm::admission::pending_projection(
                machine,
                path,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
        }
    };
    entry.invoke(
        host,
        Invocation {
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

/// Step a begun run to its end, serving every request through `profile`.
pub(super) fn drive(
    machine: &mut Machine,
    profile: &Profile<'_, Host, Reply>,
    host: &mut Host,
) -> (Result<Value, Fault>, u64) {
    loop {
        match machine.next_stop() {
            Stop::Request(request) => {
                let reply = dispatch(profile, host, machine, &request);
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
