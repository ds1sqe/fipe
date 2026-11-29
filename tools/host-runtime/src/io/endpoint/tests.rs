use super::*;
use crate::buffer::{Accounting, Limits};
use crate::work::Scope;
use crate::{Cleanup, Event, Ownership};
use std::{
    collections::VecDeque,
    fs::{self, OpenOptions},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// The `t.Reader` and `t.Writer` witnesses of one checked unit.
fn witnesses() -> (ResourceType, ResourceType) {
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .module(
            "t",
            "pub type resource Reader\npub type resource Writer\n\
             pub reader: () -> Reader\npub writer: Reader -> Writer",
        )
        .unwrap();
    let mut session = fipe::session::Session::new(declarations);
    let fipe::embed::Outcome::Done(report) =
        session.line("t.writer (t.reader ())")
    else {
        panic!("checked Reader witness");
    };
    let unit = report.unit.unwrap();
    let tables = unit.tables();
    let get = |name| ResourceType::registered(&tables, "t", name).unwrap();
    (get("Reader"), get("Writer"))
}

/// A granted endpoint with its Reader and Writer aliases.
fn endpoint(mut owner: Owner) -> (Endpoint, Value, Value) {
    owner.grant_read(true);
    owner.grant_write(true);
    let mut endpoint = Endpoint::new(owner);
    let (reader, writer) = witnesses();
    let reader = endpoint.bind(Right::Read, &reader).unwrap();
    let writer = endpoint.bind(Right::Write, &writer).unwrap();
    (endpoint, reader, writer)
}

/// A scope caller and its Budget over a fresh Host.
struct Rig {
    host: Host,
    scope: Scope,
    budget: Budget,
}
impl Rig {
    fn new(local: Limits) -> Self {
        let mut host = Host::with_limits(Limits::default()).unwrap();
        let scope = host.scope(local).unwrap();
        let budget = scope.budget().unwrap();
        Self {
            host,
            scope,
            budget,
        }
    }
    fn read(
        &self,
        e: &Endpoint,
        alias: &Value,
        max: usize,
    ) -> Result<Read, Failure> {
        e.read(alias, max, &self.budget, &self.host, &self.scope.caller)
    }
    fn write(
        &self,
        e: &Endpoint,
        alias: &Value,
        progress: &mut WriteProgress<'_>,
    ) -> Result<usize, Failure> {
        e.write(
            alias,
            progress,
            &self.budget,
            &self.host,
            &self.scope.caller,
        )
    }
    fn flush(&self, e: &Endpoint, alias: &Value) -> Result<(), Failure> {
        e.flush(alias, &self.budget, &self.host, &self.scope.caller)
    }
    fn committed(&self, dimension: Dimension) -> u64 {
        let local = self.scope.accounting();
        assert_eq!(self.host.accounting().unwrap(), local);
        assert_eq!(local.used(dimension), local.committed(dimension));
        local.committed(dimension)
    }
    fn untouched(&self) {
        assert_eq!(self.scope.accounting(), Accounting::default());
        assert_eq!(self.host.accounting().unwrap(), Accounting::default());
    }
}

fn kind(result: Result<impl std::fmt::Debug, Failure>) -> Kind {
    match result {
        Err(Failure::Io(error)) => error.kind,
        other => panic!("expected io data, got {other:?}"),
    }
}

enum Step {
    Accept(usize),
    Data(&'static [u8]),
    Fail(io::Error),
}
#[derive(Default)]
struct Log {
    steps: VecDeque<Step>,
    calls: usize,
    written: Vec<u8>,
}
/// A provider that plays its steps, one per native call, and logs them.
#[derive(Clone, Default)]
struct Script(Arc<Mutex<Log>>);
impl Script {
    fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        let script = Self::default();
        script.0.lock().unwrap().steps.extend(steps);
        script
    }
    fn next(&self) -> Option<Step> {
        let mut log = self.0.lock().unwrap();
        log.calls += 1;
        log.steps.pop_front()
    }
    fn calls(&self) -> usize {
        self.0.lock().unwrap().calls
    }
    fn written(&self) -> Vec<u8> {
        self.0.lock().unwrap().written.clone()
    }
}
impl io::Read for Script {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.next() {
            Some(Step::Data(bytes)) => {
                buf[..bytes.len()].copy_from_slice(bytes);
                Ok(bytes.len())
            }
            Some(Step::Fail(error)) => Err(error),
            _ => Ok(0),
        }
    }
}
impl io::Write for Script {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self.next() {
            Some(Step::Accept(count)) => {
                let keep = count.min(buf.len());
                self.0.lock().unwrap().written.extend(&buf[..keep]);
                Ok(count)
            }
            Some(Step::Fail(error)) => Err(error),
            _ => Ok(buf.len()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self.next() {
            Some(Step::Fail(error)) => Err(error),
            _ => Ok(()),
        }
    }
}

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir()
        .join(format!("fipe-endpoint-{}-{name}", std::process::id()));
    let _ = fs::remove_file(&path);
    path
}

#[test]
fn abcd_is_written_two_and_two_to_a_real_file() {
    let path = scratch("abcd");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let (e, _, writer) = endpoint(Owner::supplied(file, Ownership::Session));
    let caller = Rig::new(Limits::default());
    for half in [b"AB", b"CD"] {
        let mut progress = WriteProgress::new(half);
        assert_eq!(caller.write(&e, &writer, &mut progress), Ok(2));
        assert!(progress.remaining().is_empty());
    }
    assert_eq!(caller.flush(&e, &writer), Ok(()));
    assert_eq!(fs::read(&path).unwrap(), b"ABCD");
    assert_eq!(caller.committed(Dimension::Requests), 3);
    assert_eq!(caller.committed(Dimension::OutputBytes), 4);
    assert_eq!(caller.committed(Dimension::NativeWrittenBytes), 4);
    fs::remove_file(path).unwrap();
}

#[test]
fn one_cursor_offers_cd_once_ab_is_accepted() {
    let script = Script::new([Step::Accept(2), Step::Accept(2)]);
    let (e, _, writer) = endpoint(Owner::scripted(script.clone()));
    let caller = Rig::new(Limits::default());
    let mut progress = WriteProgress::new(b"ABCD");
    assert_eq!(caller.write(&e, &writer, &mut progress), Ok(2));
    assert_eq!(progress.remaining(), b"CD");
    assert_eq!(caller.write(&e, &writer, &mut progress), Ok(2));
    assert_eq!(script.written(), b"ABCD");
    // A finished cursor makes no call and no charge.
    assert_eq!(caller.write(&e, &writer, &mut progress), Ok(0));
    assert_eq!(script.calls(), 2);
    assert_eq!(caller.committed(Dimension::Requests), 2);
    assert_eq!(caller.committed(Dimension::NativeWrittenBytes), 4);
}

#[test]
fn a_failure_after_ab_reports_the_accepted_prefix() {
    let script = Script::new([
        Step::Accept(2),
        Step::Fail(io::ErrorKind::BrokenPipe.into()),
    ]);
    let (e, _, writer) = endpoint(Owner::scripted(script.clone()));
    let caller = Rig::new(Limits::default());
    let mut progress = WriteProgress::new(b"ABCD");
    assert_eq!(caller.write(&e, &writer, &mut progress), Ok(2));
    let Err(Failure::Io(error)) = caller.write(&e, &writer, &mut progress)
    else {
        panic!("the second attempt fails");
    };
    assert_eq!(error.kind, Kind::Native);
    assert_eq!(
        error.progress,
        Progress::WritePrefix {
            accepted: 2,
            uncertain: false
        }
    );
    assert_eq!(progress.remaining(), b"CD");
    assert_eq!(script.written(), b"AB");
    assert_eq!(caller.committed(Dimension::Requests), 2);
    assert_eq!(caller.committed(Dimension::OutputBytes), 2);
    assert_eq!(caller.committed(Dimension::NativeWrittenBytes), 2);
}

#[test]
fn invalid_counts_are_no_progress_or_protocol() {
    let script = Script::new([Step::Accept(0), Step::Accept(3)]);
    let (e, _, writer) = endpoint(Owner::scripted(script));
    let caller = Rig::new(Limits::default());
    let mut progress = WriteProgress::new(b"AB");
    let Err(Failure::Io(error)) = caller.write(&e, &writer, &mut progress)
    else {
        panic!("zero accepted");
    };
    assert_eq!(
        (error.kind, error.progress),
        (Kind::NoProgress, Progress::None)
    );
    let Err(Failure::Io(error)) = caller.write(&e, &writer, &mut progress)
    else {
        panic!("three of two accepted");
    };
    assert_eq!(error.kind, Kind::Protocol);
    assert_eq!(
        error.progress,
        Progress::WritePrefix {
            accepted: 0,
            uncertain: true
        }
    );
    assert_eq!(progress.remaining(), b"AB");
    assert_eq!(caller.committed(Dimension::Requests), 2);
    assert_eq!(caller.committed(Dimension::OutputBytes), 0);
    // The unknown effect is bounded by the offered bytes.
    assert_eq!(caller.committed(Dimension::NativeWrittenBytes), 2);
}

#[test]
fn bytes_00_ff_round_trip_and_would_block_is_not_eof() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    let (e, reader, writer) =
        endpoint(Owner::supplied(stream, Ownership::Session));
    let caller = Rig::new(Limits::default());
    assert_eq!(kind(caller.read(&e, &reader, 16)), Kind::WouldBlock);

    let bytes = [0x00, 0xFF];
    let mut progress = WriteProgress::new(&bytes);
    assert_eq!(caller.write(&e, &writer, &mut progress), Ok(2));
    let mut echoed = [0; 2];
    peer.read_exact(&mut echoed).unwrap();
    assert_eq!(echoed, bytes);
    peer.write_all(&echoed).unwrap();
    assert_eq!(caller.read(&e, &reader, 16), Ok(Read::Data(bytes.to_vec())));

    drop(peer);
    assert_eq!(caller.read(&e, &reader, 16), Ok(Read::Eof));
    assert_eq!(caller.committed(Dimension::Requests), 4);
    assert_eq!(caller.committed(Dimension::InputBytes), 2);
}

#[test]
fn interrupted_makes_one_attempt_and_charges_one_request() {
    let interrupted = || Step::Fail(io::ErrorKind::Interrupted.into());
    let script = Script::new([
        interrupted(),
        interrupted(),
        interrupted(),
        Step::Data(b"late"),
    ]);
    let (e, reader, writer) = endpoint(Owner::scripted(script.clone()));
    let caller = Rig::new(Limits::default());
    assert_eq!(kind(caller.read(&e, &reader, 4)), Kind::Interrupted);
    assert_eq!(
        (script.calls(), caller.committed(Dimension::Requests)),
        (1, 1)
    );
    let mut progress = WriteProgress::new(b"AB");
    assert_eq!(
        kind(caller.write(&e, &writer, &mut progress)),
        Kind::Interrupted
    );
    assert_eq!(
        (script.calls(), caller.committed(Dimension::Requests)),
        (2, 2)
    );
    assert_eq!(kind(caller.flush(&e, &writer)), Kind::Interrupted);
    assert_eq!(
        (script.calls(), caller.committed(Dimension::Requests)),
        (3, 3)
    );
    assert_eq!(caller.committed(Dimension::InputBytes), 0);
    assert_eq!(caller.committed(Dimension::NativeWrittenBytes), 0);
}

#[test]
fn a_spent_dimension_is_a_limit_before_any_call() {
    let script = Script::new([]);
    let (e, reader, writer) = endpoint(Owner::scripted(script.clone()));
    let caller = Rig::new(Limits::default().with(Dimension::Requests, 0));
    let limit = Kind::Limit(Dimension::Requests);
    assert_eq!(kind(caller.read(&e, &reader, 4)), limit);
    let mut progress = WriteProgress::new(b"AB");
    assert_eq!(kind(caller.write(&e, &writer, &mut progress)), limit);
    assert_eq!(kind(caller.flush(&e, &writer)), limit);
    caller.untouched();

    let caller = Rig::new(Limits::default().with(Dimension::InputBytes, 3));
    assert_eq!(
        kind(caller.read(&e, &reader, 4)),
        Kind::Limit(Dimension::InputBytes)
    );
    caller.untouched();
    assert_eq!(script.calls(), 0);
}

#[test]
fn a_closed_owner_is_closed_before_any_charge() {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let (e, reader, writer) =
        endpoint(Owner::supplied(stream, Ownership::Session));
    assert_eq!(e.owner.close(&writer), Ok(Cleanup::Closed));
    let caller = Rig::new(Limits::default());
    assert_eq!(kind(caller.read(&e, &reader, 4)), Kind::Closed);
    let mut progress = WriteProgress::new(b"AB");
    assert_eq!(kind(caller.write(&e, &writer, &mut progress)), Kind::Closed);
    assert_eq!(kind(caller.flush(&e, &writer)), Kind::Closed);
    caller.untouched();
    assert_eq!(e.owner.status().events, [Event::Close, Event::Released]);
}

#[test]
fn identity_rights_and_ranges_refuse_before_any_charge() {
    let script = Script::new([]);
    let (mut e, reader, writer) = endpoint(Owner::scripted(script.clone()));
    let mut caller = Rig::new(Limits::default());
    let mut progress = WriteProgress::new(b"AB");
    assert_eq!(kind(caller.read(&e, &reader, 0)), Kind::InvalidRange);
    assert_eq!(
        caller.read(&e, &writer, 4),
        Err(Failure::Refused(Refusal::Type))
    );
    assert_eq!(
        caller.write(&e, &reader, &mut progress),
        Err(Failure::Refused(Refusal::Type))
    );
    let (_, foreign, _) = endpoint(Owner::scripted(Script::default()));
    assert_eq!(
        caller.read(&e, &foreign, 4),
        Err(Failure::Refused(Refusal::Issuer))
    );
    // Another caller's Budget is refused for this scope.
    let other = Rig::new(Limits::default());
    assert_eq!(
        e.read(
            &reader,
            4,
            &other.budget,
            &caller.host,
            &caller.scope.caller
        ),
        Err(Failure::Refused(Refusal::Issuer))
    );
    let sibling = caller.host.scope(Limits::default()).unwrap().budget();
    assert_eq!(
        e.read(
            &reader,
            4,
            &sibling.unwrap(),
            &caller.host,
            &caller.scope.caller
        ),
        Err(Failure::Refused(Refusal::Association))
    );

    e.owner.grant_read(false);
    e.owner.grant_write(false);
    assert_eq!(kind(caller.read(&e, &reader, 4)), Kind::Denied);
    assert_eq!(kind(caller.write(&e, &writer, &mut progress)), Kind::Denied);
    assert_eq!(kind(caller.flush(&e, &writer)), Kind::Denied);
    caller.untouched();
    other.untouched();
    assert_eq!(script.calls(), 0);
}

#[test]
fn reader_and_writer_witnesses_stay_distinct() {
    let mut owner = Owner::scripted(Script::default());
    owner.grant_read(true);
    owner.grant_write(true);
    let mut e = Endpoint::new(owner);
    let (reader, writer) = witnesses();
    e.bind(Right::Read, &reader).unwrap();
    assert_eq!(
        e.bind(Right::Write, &reader),
        Err(Failure::Refused(Refusal::Type))
    );
    e.bind(Right::Write, &writer).unwrap();
    assert_eq!(
        e.bind(Right::Read, &writer),
        Err(Failure::Refused(Refusal::Type))
    );
    e.owner.grant_write(false);
    assert_eq!(kind(e.bind(Right::Write, &writer)), Kind::Denied);
}

#[test]
fn messages_are_capped_at_a_char_boundary() {
    let long = "\u{20ac}".repeat(100);
    let script = Script::new([Step::Fail(io::Error::other(long.clone()))]);
    let (e, _, writer) = endpoint(Owner::scripted(script));
    let caller = Rig::new(Limits::default());
    let Err(Failure::Io(error)) = caller.flush(&e, &writer) else {
        panic!("flush fails");
    };
    assert_eq!(error.kind, Kind::Native);
    assert_eq!(error.message(), &long[..255]);
    let short = IoError::new(Kind::Native, Progress::None, "short");
    assert_eq!(short.message(), "short");
}
