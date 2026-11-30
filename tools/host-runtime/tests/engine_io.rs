//! The engine's inline `io_effects` members over application endpoints.
#![cfg(all(unix, feature = "native-io"))]
use fipe::{
    library::{io::IO, Source},
    value::Value,
};
use fipe_host_runtime::{
    io::{Endpoint, Kind},
    work::{
        Accounting, Context, Dimension, Host, IoGroups, Limits,
        OperationOptions, Progress, Refusal, Scope, ScopedProgress, Selection,
        TaskEnd,
    },
    Cleanup, Event, Owner, Ownership,
};
use std::{
    io::{Read as _, Write as _},
    os::unix::net::UnixStream,
};

const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.io",
        dependencies: &["std.io"],
    },
    IO,
];
const ALL: IoGroups = IoGroups {
    streams: true,
    standard: true,
};
const KINDS: [&str; 14] = [
    "Unavailable",
    "Denied",
    "Closed",
    "Busy",
    "InvalidRange",
    "Limit",
    "WouldBlock",
    "NoProgress",
    "Interrupted",
    "UnexpectedEof",
    "Native",
    "Cancelled",
    "TimedOut",
    "Protocol",
];
const DIMENSIONS: [&str; 14] = [
    "Tasks",
    "PhysicalJobs",
    "Backings",
    "BackingBytes",
    "Views",
    "CopyBytes",
    "InputBytes",
    "OutputBytes",
    "HandoffBytes",
    "DeliveryBytes",
    "CopiedBytes",
    "InFlightBytes",
    "NativeWrittenBytes",
    "Requests",
];
const READ: &str = "io.stdin () | { Ok r => io.budget () | { Ok b => io.read r 4 b, Err e => Err e }, Err e => Err e }";
const WRITE: &str = "io.stdout () | { Ok w => io.budget () | { Ok b => io.write w [80, 0, 255] b, Err e => Err e }, Err e => Err e }";
const FLUSH: &str = "io.stderr () | { Ok w => io.budget () | { Ok b => io.flush w b, Err e => Err e }, Err e => Err e }";
// Programs over a supplied Reader or Writer, for revocation and S1.
const READ_WITH: &str =
    "r => io.budget () | { Ok b => io.read r 4 b, Err e => Err e }";
const WRITE_WITH: &str =
    "w => io.budget () | { Ok b => io.write w [1] b, Err e => Err e }";
const FLUSH_WITH: &str =
    "w => io.budget () | { Ok b => io.flush w b, Err e => Err e }";

fn context(groups: IoGroups) -> Context {
    Context::new(
        &Selection {
            io: Some(groups),
            ..Selection::default()
        },
        SOURCES,
        "use std.io",
    )
    .unwrap()
}
fn host() -> Host {
    Host::with_io_limits(Limits::default(), Limits::default()).unwrap()
}
/// An endpoint over one end of a socket pair, and the peer end.
fn endpoint(read: bool, write: bool) -> (Endpoint, UnixStream) {
    let (ours, peer) = UnixStream::pair().unwrap();
    let mut owner = Owner::supplied(ours, Ownership::Session);
    owner.grant_read(read);
    owner.grant_write(write);
    (Endpoint::new(owner), peer)
}
fn run(
    context: &mut Context,
    host: &mut Host,
    source: &str,
    input: Option<Value>,
) -> Value {
    let checked = context.prepare(source).unwrap();
    let Progress::Done(Ok(value)) =
        context.execute(host, &checked, input).unwrap().1
    else {
        panic!("{source} did not complete");
    };
    value
}
/// Run `source` as a scope task to its computed value.
fn scoped(
    scope: &mut Scope,
    context: &mut Context,
    host: &mut Host,
    source: &str,
) -> Value {
    let checked = context.prepare(source).unwrap();
    let (task, mut progress) = scope
        .execute(context, host, &checked, None, OperationOptions::None)
        .unwrap();
    for _ in 0..100 {
        if let ScopedProgress::Done(report) = progress {
            let TaskEnd::Computed { value, .. } = report.end else {
                panic!("{source} did not compute");
            };
            return value;
        }
        progress = scope.observe(host, &task).unwrap();
    }
    panic!("{source} did not finish");
}
/// A checked io Result: the Ok payload, or the Err's `Kind` as Rust prints it.
fn io(value: &Value) -> Result<Value, String> {
    let Value::Record(result) = value else {
        panic!("a Result");
    };
    if result.constructor == 0 {
        return Ok(result.fields[0].clone());
    }
    let Value::Record(error) = &result.fields[0] else {
        panic!("an io Error");
    };
    let Value::Record(kind) = &error.fields[0] else {
        panic!("a Kind");
    };
    let label = KINDS[kind.constructor];
    Err(match kind.fields.first() {
        Some(Value::Record(dimension)) => {
            format!("{label}({})", DIMENSIONS[dimension.constructor])
        }
        _ => label.to_owned(),
    })
}
fn kind(kind: Kind) -> Result<Value, String> {
    Err(format!("{kind:?}"))
}
/// The bytes of a `Data` read.
fn data(value: &Value) -> Vec<u8> {
    let Value::Record(read) = value else {
        panic!("a Read");
    };
    assert_eq!(read.constructor, 0, "Data");
    let Value::Seq(bytes) = &read.fields[0] else {
        panic!("bytes");
    };
    bytes
        .iter()
        .map(|byte| match byte {
            Value::Int(byte) => u8::try_from(*byte).unwrap(),
            _ => panic!("a byte"),
        })
        .collect()
}
fn committed(accounting: &Accounting) -> [u64; 4] {
    [
        Dimension::Requests,
        Dimension::InputBytes,
        Dimension::OutputBytes,
        Dimension::NativeWrittenBytes,
    ]
    .map(|dimension| accounting.committed(dimension))
}

#[test]
fn every_inline_member_succeeds_through_a_checked_machine() {
    let mut context = context(ALL);
    let mut host = host();
    let (stdin, mut input) = endpoint(true, false);
    let (stdout, mut output) = endpoint(false, true);
    let (stderr, _errors) = endpoint(false, true);
    for (name, endpoint) in
        [("stdin", stdin), ("stdout", stdout), ("stderr", stderr)]
    {
        assert!(host.grant_io(name, Some(endpoint)).unwrap().is_none());
    }
    assert_eq!(host.grant_io("stdio", None).err(), Some(Refusal::Name));

    for source in [
        "io.stdin ()",
        "io.stdout ()",
        "io.stderr ()",
        "io.budget ()",
    ] {
        let value = run(&mut context, &mut host, source, None);
        assert!(matches!(io(&value), Ok(Value::Resource(_))), "{source}");
    }
    assert_eq!(committed(&host.accounting().unwrap()), [0; 4]);

    input.write_all(b"AB").unwrap();
    let read = run(&mut context, &mut host, READ, None);
    assert_eq!(data(&io(&read).unwrap()), b"AB");
    let written = run(&mut context, &mut host, WRITE, None);
    assert_eq!(io(&written), Ok(Value::Int(3)));
    let mut bytes = [0; 3];
    output.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, [80, 0, 255]);
    let flushed = run(&mut context, &mut host, FLUSH, None);
    assert_eq!(io(&flushed), Ok(Value::Unit));
    // One request per attempt; bytes as read and as accepted.
    assert_eq!(committed(&host.accounting().unwrap()), [3, 2, 3, 3]);

    // In a scope, the scope's Book is charged with the global one.
    let mut scope = host.scope(Limits::default()).unwrap();
    input.write_all(b"CD").unwrap();
    let value = scoped(&mut scope, &mut context, &mut host, READ);
    assert_eq!(data(&io(&value).unwrap()), b"CD");
    assert_eq!(committed(&scope.accounting()), [1, 2, 0, 0]);
    assert_eq!(committed(&host.accounting().unwrap()), [4, 4, 3, 3]);

    // A scope's Budget does not spend for the standalone caller.
    let value = scoped(&mut scope, &mut context, &mut host, "io.budget ()");
    let budget = io(&value).unwrap();
    let checked = context
        .prepare("b => io.stdin () | { Ok r => io.read r 1 b, Err e => Err e }")
        .unwrap();
    let before = host.accounting().unwrap();
    let Progress::Done(Err(fault)) = context
        .execute(&mut host, &checked, Some(budget))
        .unwrap()
        .1
    else {
        panic!("a foreign budget faults");
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Host(format!("{:?}", Refusal::Association))
    );
    assert_eq!(host.accounting().unwrap(), before);
}

#[test]
fn members_refuse_when_unselected_or_revoked() {
    let mut host = host();
    let (stdin, mut input) = endpoint(true, false);
    let (stdout, _output) = endpoint(false, true);
    host.grant_io("stdin", Some(stdin)).unwrap();
    host.grant_io("stdout", Some(stdout)).unwrap();
    input.write_all(b"X").unwrap();

    // An unselected group has no entries: refused before any call.
    let mut scope = host.scope(Limits::default()).unwrap();
    for (groups, sources) in [
        (
            IoGroups {
                streams: true,
                standard: false,
            },
            &["io.stdin ()", "io.stdout ()", "io.stderr ()"][..],
        ),
        (
            IoGroups {
                streams: false,
                standard: true,
            },
            &[
                "r b => io.read r 1 b",
                "w b => io.write w [0] b",
                "w b => io.flush w b",
                "io.budget ()",
            ][..],
        ),
    ] {
        let mut context = context(groups);
        for source in sources {
            let checked = context.prepare(source).unwrap();
            let global = host.accounting().unwrap();
            let local = scope.accounting();
            assert_eq!(
                context.execute(&mut host, &checked, None).err(),
                Some(Refusal::Member),
                "{source}"
            );
            assert_eq!(
                scope
                    .execute(
                        &mut context,
                        &mut host,
                        &checked,
                        None,
                        OperationOptions::None
                    )
                    .err(),
                Some(Refusal::Member),
                "{source}"
            );
            assert_eq!(host.accounting().unwrap(), global, "{source}");
            assert_eq!(scope.accounting(), local, "{source}");
        }
    }
    drop(scope);

    // A revoked grant is `Denied`, an absent stream `Unavailable`, both
    // before any charge or native call.
    let mut context = context(ALL);
    let reader =
        io(&run(&mut context, &mut host, "io.stdin ()", None)).unwrap();
    let writer =
        io(&run(&mut context, &mut host, "io.stdout ()", None)).unwrap();
    let before = host.accounting().unwrap();
    for (name, revoke) in [("stdin", true), ("stdout", false)] {
        let mut endpoint = host.grant_io(name, None).unwrap().unwrap();
        if revoke {
            endpoint.owner_mut().grant_read(false);
        } else {
            endpoint.owner_mut().grant_write(false);
        }
        host.grant_io(name, Some(endpoint)).unwrap();
    }
    for (source, input) in [
        ("io.stdin ()", None),
        ("io.stdout ()", None),
        (READ_WITH, Some(&reader)),
        (WRITE_WITH, Some(&writer)),
        (FLUSH_WITH, Some(&writer)),
    ] {
        let value = run(&mut context, &mut host, source, input.cloned());
        assert_eq!(io(&value), kind(Kind::Denied), "{source}");
    }
    let value = run(&mut context, &mut host, "io.stderr ()", None);
    assert_eq!(io(&value), kind(Kind::Unavailable));
    assert_eq!(host.accounting().unwrap(), before);

    // The pending byte is still there once the grant is back.
    let mut granted = host.grant_io("stdin", None).unwrap().unwrap();
    granted.owner_mut().grant_read(true);
    host.grant_io("stdin", Some(granted)).unwrap();
    let value = run(&mut context, &mut host, READ_WITH, Some(reader));
    assert_eq!(data(&io(&value).unwrap()), b"X");

    // Without a configured caller Book there is no budget.
    let mut bare = Host::with_limits(Limits::default()).unwrap();
    let value = run(&mut context, &mut bare, "io.budget ()", None);
    assert_eq!(io(&value), kind(Kind::Unavailable));

    // A spent caller dimension is `Limit` data before any call.
    let spent = Limits::default().with(Dimension::Requests, 0);
    let mut tight = Host::with_io_limits(Limits::default(), spent).unwrap();
    let (stdin, mut input) = endpoint(true, false);
    tight.grant_io("stdin", Some(stdin)).unwrap();
    input.write_all(b"Y").unwrap();
    let value = run(&mut context, &mut tight, READ, None);
    assert_eq!(io(&value), kind(Kind::Limit(Dimension::Requests)));
    assert_eq!(committed(&tight.accounting().unwrap()), [0; 4]);
}

/// S1 over std.io: an owner-side close refuses a second Machine's read,
/// keeps the first read's outcome and releases the stream once.
#[test]
fn s1_owner_close_refuses_a_later_read_and_releases_once() {
    let mut context = context(ALL);
    let mut host = host();
    let (mut stdin, mut peer) = endpoint(true, false);
    let retirement = stdin.owner_mut().retirement();
    host.grant_io("stdin", Some(stdin)).unwrap();
    peer.write_all(b"PING").unwrap();

    let reader =
        io(&run(&mut context, &mut host, "io.stdin ()", None)).unwrap();
    let first = run(&mut context, &mut host, READ_WITH, Some(reader.clone()));
    assert_eq!(data(&io(&first).unwrap()), b"PING");

    let mut endpoint = host.grant_io("stdin", None).unwrap().unwrap();
    assert_eq!(endpoint.owner_mut().close(&reader), Ok(Cleanup::Closed));
    host.grant_io("stdin", Some(endpoint)).unwrap();

    let before = host.accounting().unwrap();
    let second = run(&mut context, &mut host, READ_WITH, Some(reader));
    assert_eq!(io(&second), kind(Kind::Closed));
    let again = run(&mut context, &mut host, "io.stdin ()", None);
    assert_eq!(io(&again), kind(Kind::Closed));
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(data(&io(&first).unwrap()), b"PING");

    assert_eq!(retirement.status().events, [Event::Close, Event::Released]);
    drop(host);
    assert_eq!(retirement.status().events, [Event::Close, Event::Released]);
}
