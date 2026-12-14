#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use fipe::{
    admit::{
        CheckedMachine, CheckedSession, Entry, CheckedDeclarations, Limits,
        ProducerLimits, Profile, ProfileLimits, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::Outcome,
    value::{resource::ResourceType, Value},
};
use fipe_lifecycle_host_proof::{
    Cleanup, Completion, Driver, Event, Owner, Ownership, Progress, ReadJob,
    Refusal, Status,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    process::Command,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
static SERIAL: AtomicU64 = AtomicU64::new(0);
const READ: &str = "f = io.acquire ()\nio.read f";
struct Fixture {
    dir: PathBuf,
    writer_open: Option<JoinHandle<File>>,
    writer: Option<File>,
    job: Option<ReadJob>,
}
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fipe-lifecycle-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        Self {
            dir,
            writer_open: None,
            writer: None,
            job: None,
        }
    }
    fn regular(&self) -> PathBuf {
        let path = self.dir.join("file");
        fs::write(&path, "abc").unwrap();
        path
    }
    fn fifo(&mut self) -> PathBuf {
        let path = self.dir.join("fifo");
        assert!(Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let peer = path.clone();
        self.writer_open = Some(thread::spawn(move || {
            OpenOptions::new().write(true).open(peer).unwrap()
        }));
        path
    }
    fn pending(&mut self, progress: Progress) {
        let Progress::Pending(job) = progress else {
            panic!("native pending read");
        };
        self.job = Some(job);
        if let Some(open) = self.writer_open.take() {
            self.writer = Some(open.join().unwrap());
        }
    }
    fn complete(&mut self) -> Completion {
        self.writer.as_mut().unwrap().write_all(b"abc").unwrap();
        self.job.take().unwrap().finish()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Open read/write solely as an owned failure guard: it unblocks either
        // FIFO open and keeps a peer available until the actual worker is joined.
        let rescue = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.dir.join("fifo"))
            .ok();
        if let Some(open) = self.writer_open.take() {
            self.writer = Some(open.join().unwrap());
        }
        if let Some(mut peer) = self.writer.take().or(rescue) {
            let _ = peer.write_all(b"abc");
        }
        if let Some(job) = self.job.take() {
            let _ = job.finish();
        }
        fs::remove_dir_all(&self.dir).unwrap();
    }
}
fn owner(path: PathBuf, ownership: Ownership) -> Owner {
    let mut owner = Owner::new(path, ownership);
    owner.grant_read(true);
    owner
}
fn acquired(driver: &mut Driver, owner: &mut Owner) -> Value {
    let Progress::Done(Ok(alias)) =
        driver.start(owner, "io.acquire ()", None).unwrap()
    else {
        panic!("checked acquisition");
    };
    alias
}
/// The witness an `Other` acquisition owes, read through the pending call's
/// `Invocation` in a separate checked session.
fn other_witness() -> ResourceType {
    let declarations = || {
        let mut declarations = Declarations::new();
        declarations
            .module("io", "pub type resource Other\npub other: () -> Other")
            .unwrap();
        declarations
    };
    let checked_declarations =
        CheckedDeclarations::check(&declarations(), &[], Limits::default()).unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "other")
        .unwrap();
    let entry = Entry::new(
        checked_declarations.declaration(selector).unwrap(),
        Transport::Value,
        |(), mut call| call.pending_resource_type().unwrap(),
    );
    let profile =
        Profile::new(checked_declarations, vec![entry], ProfileLimits::default()).unwrap();
    let mut session = CheckedSession::new(
        declarations(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line("io.other ()") else {
        panic!("checked other");
    };
    let code = report.unwrap().into_executable().unwrap();
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(100_000));
    assert!(matches!(
        machine.run(&code, limits).unwrap(),
        Outcome::Request(_)
    ));
    machine.dispatch(&mut (), limits).unwrap().into_parts().1
}
fn count(status: &Status, event: &Event) -> usize {
    status.events.iter().filter(|item| *item == event).count()
}
fn blocked(owner: &Owner) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = owner.status();
        if let Some((task, fd)) =
            status.events.iter().rev().find_map(|event| match event {
                Event::Worker { task, fd } => Some((task, fd)),
                _ => None,
            })
        {
            let path = format!("/proc/{task}/syscall");
            if let Ok(syscall) = fs::read_to_string(&path) {
                let fields: Vec<_> = syscall.split_whitespace().collect();
                if fields.len() >= 4
                    && fields[0] == "0"
                    && u64::from_str_radix(
                        fields[1].trim_start_matches("0x"),
                        16,
                    )
                    .ok()
                        == Some(u64::from(fd.cast_unsigned()))
                    && fields[3] == "0x3"
                {
                    println!("BLOCKED {path}: {syscall}");
                    assert!(status.active);
                    assert_eq!(
                        count(&status, &Event::Returned) + 1,
                        count(&status, &Event::Start)
                    );
                    return;
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "read syscall not observed: {status:?}"
        );
        thread::yield_now();
    }
}
fn success(driver: &mut Driver, owner: &mut Owner, completion: &Completion) {
    let Progress::Done(Ok(value)) = driver.deliver(owner, completion).unwrap()
    else {
        panic!("completed VM read");
    };
    assert_eq!(value, Value::text("abc"));
}
fn refused(progress: &Progress) {
    assert!(matches!(progress, Progress::Done(Err(_))));
}
fn retired(status: &Status) {
    assert_eq!(status.cleanup, Cleanup::Closed);
    for event in [
        Event::Start,
        Event::Returned,
        Event::BufferRetired,
        Event::Released,
    ] {
        assert_eq!(count(status, &event), 1, "{status:?}");
    }
    let position = |event| {
        status
            .events
            .iter()
            .position(|item| *item == event)
            .unwrap()
    };
    let worker = status
        .events
        .iter()
        .position(|event| matches!(event, Event::Worker { .. }))
        .unwrap();
    assert!(position(Event::Open) < position(Event::Start));
    assert!(position(Event::Start) < worker);
    assert!(worker < position(Event::Returned));
    assert!(position(Event::Returned) < position(Event::BufferRetired));
    assert!(position(Event::BufferRetired) < position(Event::Released));
    println!("RETIRED {status:?}");
}
#[test]
fn physical_fifo_alias_close_refusal_and_stable_retirement() {
    let mut fixture = Fixture::new();
    let mut owner = owner(fixture.fifo(), Ownership::Session);
    let mut driver = Driver::default();
    fixture.pending(driver.start(&mut owner, READ, None).unwrap());
    let alias = owner.alias().unwrap();
    let copy = alias.clone();
    drop(copy);
    blocked(&owner);
    assert_eq!(owner.close(&alias), Ok(Cleanup::Pending));
    assert_eq!(owner.close(&alias), Ok(Cleanup::Pending));
    let mut second = Driver::default();
    let refusal = second.replay(&driver, &mut owner, alias.clone()).unwrap();
    let Progress::Done(Err(fault)) = refusal else {
        panic!("checked close refusal");
    };
    assert_eq!(fault.reason, fipe::value::Reason::Host("Closed".into()));
    assert_eq!(owner.begin_read(&alias).err(), Some(Refusal::Closed));
    assert_eq!(count(&owner.status(), &Event::Start), 1);
    let completion = fixture.complete();
    success(&mut driver, &mut owner, &completion);
    assert_eq!(
        driver.deliver(&mut owner, &completion).err(),
        Some(Refusal::Association)
    );
    assert_eq!(
        second.deliver(&mut owner, &completion).err(),
        Some(Refusal::Association)
    );
    assert_eq!(owner.close(&alias), Ok(Cleanup::Closed));
    retired(&owner.status());
    let status = owner.status();
    assert_eq!(count(&status, &Event::Published), 1);
    let position = |event| {
        status
            .events
            .iter()
            .position(|item| *item == event)
            .unwrap()
    };
    assert!(position(Event::Close) < position(Event::Returned));
    assert!(position(Event::Released) < position(Event::Published));
}
#[test]
fn reset_pending_rejects_stale_reply_to_fresh_waiting_machine() {
    let mut fixture = Fixture::new();
    let mut owner = owner(fixture.fifo(), Ownership::Session);
    let mut driver = Driver::default();
    fixture.pending(driver.start(&mut owner, READ, None).unwrap());
    blocked(&owner);
    let reset = driver.reset(&mut owner).unwrap();
    assert_eq!(reset.cleanup, Cleanup::Pending);
    assert!(reset.active);
    assert!(owner.status().active);
    assert_eq!(count(&owner.status(), &Event::Released), 0);
    let mut fresh_fixture = Fixture::new();
    let mut fresh_owner = self::owner(fresh_fixture.fifo(), Ownership::Session);
    fresh_fixture.pending(driver.start(&mut fresh_owner, READ, None).unwrap());
    blocked(&fresh_owner);
    let stale = fixture.complete();
    assert_eq!(
        driver.deliver(&mut fresh_owner, &stale).err(),
        Some(Refusal::Association)
    );
    assert_eq!(count(&owner.status(), &Event::Published), 0);
    retired(&owner.status());
    let current = fresh_fixture.complete();
    success(&mut driver, &mut fresh_owner, &current);
    fresh_owner.dispose().unwrap();
    retired(&fresh_owner.status());
}
#[test]
fn wrapper_loss_preserves_worker_storage_and_retained_status() {
    let mut fixture = Fixture::new();
    let mut owner = owner(fixture.fifo(), Ownership::Session);
    let mut driver = Driver::default();
    fixture.pending(driver.start(&mut owner, READ, None).unwrap());
    blocked(&owner);
    let retirement = owner.retirement();
    drop(owner);
    drop(driver);
    assert_eq!(retirement.status().cleanup, Cleanup::Pending);
    assert_eq!(count(&retirement.status(), &Event::Released), 0);
    assert_eq!(fixture.complete().result, Ok(b"abc".to_vec()));
    retired(&retirement.status());
}
#[test]
fn grants_identity_alias_drop_and_borrowed_disposal() {
    let fixture = Fixture::new();
    let path = fixture.regular();
    let mut owner = owner(path, Ownership::Borrowed);
    let mut driver = Driver::default();
    let alias = acquired(&mut driver, &mut owner);
    let Value::Resource(reference) = &alias else {
        unreachable!()
    };
    let domain = reference.domain().clone();
    let witness = reference.resource_type().clone();
    let issue = |bytes: Vec<u8>| domain.issue(&witness, Rc::from(bytes));
    assert_eq!(owner.begin_read(&Value::Int(0)).err(), Some(Refusal::Type));
    let foreign = fipe::value::resource::ResourceDomain::new()
        .issue(&witness, Rc::from(reference.key()));
    assert_eq!(owner.begin_read(&foreign).err(), Some(Refusal::Issuer));
    assert_eq!(owner.begin_read(&issue(vec![])).err(), Some(Refusal::Key));
    let mut key = reference.key().to_vec();
    key[0] = 1;
    assert_eq!(owner.begin_read(&issue(key)).err(), Some(Refusal::Slot));
    let mut key = reference.key().to_vec();
    key[8] = 2;
    assert_eq!(
        owner.begin_read(&issue(key)).err(),
        Some(Refusal::Generation)
    );
    let wrong = domain.issue(&other_witness(), Rc::from(reference.key()));
    assert_eq!(owner.begin_read(&wrong).err(), Some(Refusal::Type));
    refused(
        &Driver::default()
            .start(&mut owner, "io.other ()", Some(alias.clone()))
            .unwrap(),
    );
    owner.grant_read(false);
    assert_eq!(owner.begin_read(&alias).err(), Some(Refusal::Grant));
    assert_eq!(count(&owner.status(), &Event::Start), 0);
    owner.grant_read(true);
    assert_eq!(
        owner
            .open(&fixture.dir.join("outside"), witness.clone())
            .err(),
        Some(Refusal::Path)
    );
    assert_eq!(count(&owner.status(), &Event::Start), 0);
    let completion = owner.begin_read(&alias).unwrap().finish();
    assert_eq!(completion.result, Ok(b"abc".to_vec()));
    assert_eq!(
        driver.deliver(&mut owner, &completion).err(),
        Some(Refusal::Association)
    );
    let stale = issue(reference.key().to_vec());
    drop(alias);
    assert_eq!(count(&owner.status(), &Event::Released), 0);
    let disposal = owner.dispose().unwrap();
    assert_eq!(disposal.cleanup, Cleanup::Open);
    assert!(!disposal.active);
    assert_eq!(owner.begin_read(&stale).err(), Some(Refusal::Session));
    let file = owner.take_borrowed().unwrap();
    drop(file);
    assert_eq!(owner.status().cleanup, Cleanup::Closed);
    assert_eq!(count(&owner.status(), &Event::Released), 0);
}
#[test]
fn read_error_and_injected_cleanup_failure_remain_separate() {
    let fixture = Fixture::new();
    // Linux read(2) on an opened directory returns a real IsADirectory error.
    let mut owner = owner(fixture.dir.clone(), Ownership::Session);
    let mut driver = Driver::default();
    owner.inject_cleanup_failure();
    let Progress::Pending(job) = driver.start(&mut owner, READ, None).unwrap()
    else {
        panic!("directory read");
    };
    let alias = owner.alias().unwrap();
    let completion = job.finish();
    assert!(matches!(
        driver.deliver(&mut owner, &completion).unwrap(),
        Progress::Done(Err(_))
    ));
    assert_eq!(completion.result, Err(io::ErrorKind::IsADirectory));
    owner.grant_read(false);
    assert_eq!(owner.close(&alias), Ok(Cleanup::Failed));
    assert_eq!(owner.close(&alias), Ok(Cleanup::Failed));
    let status = owner.status();
    assert_eq!(status.primary_error, Some(io::ErrorKind::IsADirectory));
    assert_eq!(status.cleanup_error, Some("injected cleanup failure"));
    assert_eq!(count(&status, &Event::CleanupFailed), 1);
    assert_eq!(count(&status, &Event::Released), 0);
    let retained = owner.retirement();
    retained.drain_failed().unwrap();
    retained.drain_failed().unwrap();
    assert_eq!(count(&retained.status(), &Event::Released), 1);
    assert_eq!(owner.close(&alias), Ok(Cleanup::Failed));
    println!("ERRORS {:?}", retained.status());
}
#[test]
fn grant_before_open_and_owner_cleanup_after_revocation() {
    let fixture = Fixture::new();
    let mut owner = Owner::new(fixture.regular(), Ownership::Session);
    refused(
        &Driver::default()
            .start(&mut owner, "io.acquire ()", None)
            .unwrap(),
    );
    assert!(owner.status().events.is_empty());
    owner.grant_read(true);
    let alias = acquired(&mut Driver::default(), &mut owner);
    owner.grant_read(false);
    assert_eq!(owner.begin_read(&alias).err(), Some(Refusal::Grant));
    assert_eq!(owner.close(&alias), Ok(Cleanup::Closed));
    assert_eq!(count(&owner.status(), &Event::Start), 0);
    assert_eq!(count(&owner.status(), &Event::Released), 1);
}

#[test]
fn cross_driver_completion_refuses_while_another_machine_waits() {
    let mut first = Fixture::new();
    let mut first_owner = owner(first.fifo(), Ownership::Session);
    let mut first_driver = Driver::default();
    first.pending(first_driver.start(&mut first_owner, READ, None).unwrap());
    blocked(&first_owner);
    let mut second = Fixture::new();
    let mut second_owner = owner(second.fifo(), Ownership::Session);
    let mut second_driver = Driver::default();
    second.pending(second_driver.start(&mut second_owner, READ, None).unwrap());
    blocked(&second_owner);
    let first_completion = first.complete();
    assert_eq!(
        second_driver
            .deliver(&mut second_owner, &first_completion)
            .err(),
        Some(Refusal::Association)
    );
    assert_eq!(count(&first_owner.status(), &Event::Published), 0);
    success(&mut first_driver, &mut first_owner, &first_completion);
    success(&mut second_driver, &mut second_owner, &second.complete());
    first_owner.dispose().unwrap();
    second_owner.dispose().unwrap();
    retired(&first_owner.status());
    retired(&second_owner.status());
}
#[test]
fn borrowed_pending_disposal_returns_payload_explicitly() {
    let mut fixture = Fixture::new();
    let mut owner = owner(fixture.fifo(), Ownership::Borrowed);
    let mut driver = Driver::default();
    fixture.pending(driver.start(&mut owner, READ, None).unwrap());
    blocked(&owner);
    let reset = driver.reset(&mut owner).unwrap();
    assert_eq!(reset.cleanup, Cleanup::Open);
    assert!(
        reset.active,
        "borrowed cleanup remains Open but reset retains physical debt"
    );
    assert_eq!(owner.take_borrowed().err().unwrap(), Refusal::Busy);
    assert_eq!(count(&owner.status(), &Event::Released), 0);
    let completion = fixture.complete();
    assert_eq!(
        driver.deliver(&mut owner, &completion).err(),
        Some(Refusal::Association)
    );
    assert_eq!(count(&owner.status(), &Event::Released), 0);
    let mut file = owner.take_borrowed().unwrap();
    fixture.writer.as_mut().unwrap().write_all(b"def").unwrap();
    let mut bytes = [0; 3];
    std::io::Read::read_exact(&mut file, &mut bytes).unwrap();
    assert_eq!(&bytes, b"def");
    drop(file);
    assert_eq!(owner.status().cleanup, Cleanup::Closed);
}
#[test]
fn dropping_all_aliases_and_language_state_keeps_owner_file() {
    let fixture = Fixture::new();
    let mut owner = owner(fixture.regular(), Ownership::Session);
    let mut driver = Driver::default();
    let alias = acquired(&mut driver, &mut owner);
    drop(alias);
    drop(driver);
    assert_eq!(count(&owner.status(), &Event::Released), 0);
    let alias = owner.alias().unwrap();
    assert_eq!(
        owner.begin_read(&alias).unwrap().finish().result,
        Ok(b"abc".to_vec())
    );
    owner.close(&alias).unwrap();
    retired(&owner.status());
}

#[test]
fn invalid_utf8_is_an_operation_error_without_losing_retirement() {
    let fixture = Fixture::new();
    let path = fixture.regular();
    fs::write(&path, [0xff, 0xfe, 0xfd]).unwrap();
    let mut owner = owner(path, Ownership::Session);
    let mut driver = Driver::default();
    let Progress::Pending(job) = driver.start(&mut owner, READ, None).unwrap()
    else {
        panic!("invalid-byte read");
    };
    let completion = job.finish();
    assert_eq!(completion.result, Ok(vec![0xff, 0xfe, 0xfd]));
    let Progress::Done(Err(fault)) =
        driver.deliver(&mut owner, &completion).unwrap()
    else {
        panic!("UTF8 refusal");
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Host("InvalidData".into())
    );
    assert_eq!(
        owner.status().primary_error,
        Some(io::ErrorKind::InvalidData)
    );
    assert_eq!(
        driver.deliver(&mut owner, &completion).err(),
        Some(Refusal::Association)
    );
    owner.dispose().unwrap();
    retired(&owner.status());
}

#[test]
fn invalid_source_profile_and_empty_replay_preserve_checked_state() {
    let fixture = Fixture::new();
    let mut owner = owner(fixture.regular(), Ownership::Session);
    let mut driver = Driver::default();
    let Progress::Done(Ok(alias)) = driver
        .start(&mut owner, "saved = 7\nf = io.acquire ()\nf", None)
        .unwrap()
    else {
        panic!("initial accepted state");
    };
    assert_eq!(
        driver.start(&mut owner, "broken =", None).err(),
        Some(Refusal::Source)
    );
    assert_eq!(
        driver
            .start(&mut owner, "use missing\nmissing.value", None)
            .err(),
        Some(Refusal::Profile)
    );
    assert_eq!(
        driver.replay(&Driver::default(), &mut owner, alias).err(),
        Some(Refusal::Association)
    );
    assert_eq!(count(&owner.status(), &Event::Start), 0);
    assert!(matches!(
        driver.start(&mut owner, "saved", None).unwrap(),
        Progress::Done(Ok(Value::Int(7)))
    ));
    let Progress::Pending(job) =
        driver.start(&mut owner, "io.read f", None).unwrap()
    else {
        panic!("original checked File remains usable");
    };
    assert_eq!(
        driver.start(&mut owner, "broken =", None).err(),
        Some(Refusal::Busy)
    );
    success(&mut driver, &mut owner, &job.finish());
    owner.dispose().unwrap();
    retired(&owner.status());
}

#[test]
fn stateful_replay_is_refused_without_poisoning_source_execution() {
    let fixture = Fixture::new();
    let mut owner = owner(fixture.regular(), Ownership::Session);
    let mut checked = Driver::default();
    let alias = acquired(&mut checked, &mut owner);
    let mut replay = Driver::default();
    assert!(matches!(
        replay.replay(&checked, &mut owner, alias.clone()).unwrap(),
        Progress::Done(Ok(_))
    ));
    assert_eq!(
        replay.start(&mut owner, "1", None).err(),
        Some(Refusal::Profile)
    );
    assert_eq!(
        replay.replay(&checked, &mut owner, alias.clone()).err(),
        Some(Refusal::Profile)
    );
    assert!(matches!(
        checked.start(&mut owner, "7", None).unwrap(),
        Progress::Done(Ok(Value::Int(7)))
    ));
    let mut target = Driver::default();
    assert_eq!(
        target.replay(&checked, &mut owner, alias.clone()).err(),
        Some(Refusal::Profile)
    );
    assert!(matches!(
        target.start(&mut owner, "3", None).unwrap(),
        Progress::Done(Ok(Value::Int(3)))
    ));
    assert_eq!(count(&owner.status(), &Event::Start), 0);
    replay.reset(&mut owner).unwrap();
    assert!(matches!(
        replay.start(&mut owner, "4", None).unwrap(),
        Progress::Done(Ok(Value::Int(4)))
    ));
    assert_eq!(owner.close(&alias), Ok(Cleanup::Closed));
}

#[test]
fn sequential_native_reads_keep_checked_values_and_fresh_associations() {
    let fixture = Fixture::new();
    let path = fixture.regular();
    fs::write(&path, b"abcdef").unwrap();
    let mut owner = owner(path, Ownership::Session);
    let mut driver = Driver::default();
    let Progress::Pending(first) = driver.start(
        &mut owner,
        "f = io.acquire ()\nfirst = io.read f\nsecond = io.read f\n(first, second)",
        None,
    ).unwrap() else { panic!("first read"); };
    let first = first.finish();
    assert_eq!(first.result, Ok(b"abc".to_vec()));
    let Progress::Pending(second) = driver.deliver(&mut owner, &first).unwrap()
    else {
        panic!("owned second read");
    };
    let second = second.finish();
    assert_eq!(second.result, Ok(b"def".to_vec()));
    assert_eq!(
        driver.start(&mut owner, "broken =", None).err(),
        Some(Refusal::Busy)
    );
    assert_eq!(
        driver.deliver(&mut owner, &first.clone()).err(),
        Some(Refusal::Association)
    );
    assert_eq!(count(&owner.status(), &Event::Published), 1);
    let Progress::Done(Ok(Value::Tuple(values))) =
        driver.deliver(&mut owner, &second).unwrap()
    else {
        panic!("original checked continuation");
    };
    assert_eq!(values.as_slice(), [Value::text("abc"), Value::text("def")]);
    assert_eq!(
        driver.deliver(&mut owner, &second).err(),
        Some(Refusal::Association)
    );
    assert!(
        matches!(driver.start(&mut owner, "first", None), Ok(Progress::Done(Ok(value))) if value == Value::text("abc"))
    );
    owner.dispose().unwrap();
    let status = owner.status();
    for event in [
        Event::Start,
        Event::Returned,
        Event::BufferRetired,
        Event::Published,
    ] {
        assert_eq!(count(&status, &event), 2, "{status:?}");
    }
    assert_eq!(count(&status, &Event::Open), 1);
    assert_eq!(count(&status, &Event::Released), 1);
    println!("SEQUENTIAL TERMINAL {status:?}");
}

#[test]
fn followup_reads_recheck_close_grant_session_and_issuer() {
    for refusal in [
        Refusal::Closed,
        Refusal::Grant,
        Refusal::Session,
        Refusal::Issuer,
    ] {
        let fixture = Fixture::new();
        let mut owner = owner(fixture.regular(), Ownership::Session);
        let mut driver = Driver::default();
        let source = "f = io.acquire ()\nfirst = io.read f\nio.read f";
        let Progress::Pending(first) =
            driver.start(&mut owner, source, None).unwrap()
        else {
            panic!("first read");
        };
        let first = first.finish();
        let mut foreign =
            self::owner(fixture.dir.join("foreign"), Ownership::Session);
        match refusal {
            Refusal::Closed => {
                owner.close(&owner.alias().unwrap()).unwrap();
            }
            Refusal::Grant => owner.grant_read(false),
            Refusal::Session => {
                owner.dispose().unwrap();
            }
            Refusal::Issuer => {}
            _ => unreachable!(),
        }
        let target = if refusal == Refusal::Issuer {
            &mut foreign
        } else {
            &mut owner
        };
        let Progress::Done(Err(fault)) =
            driver.deliver(target, &first).unwrap()
        else {
            panic!("source-located followup refusal");
        };
        assert_eq!(
            fault.reason,
            fipe::value::Reason::Host(format!("{refusal:?}"))
        );
        assert_eq!(&source[fault.span.start..fault.span.end], "io.read f");
        assert!(fault.span.start > source.find("first").unwrap());
        assert_eq!(count(&owner.status(), &Event::Start), 1);
        assert_eq!(count(&foreign.status(), &Event::Start), 0);
        assert_eq!(count(&owner.status(), &Event::Published), 1);
        assert!(matches!(
            driver.start(&mut owner, "7", None),
            Ok(Progress::Done(Ok(Value::Int(7))))
        ));
        owner.dispose().unwrap();
        retired(&owner.status());
        println!("FOLLOWUP {refusal:?} {fault:?}");
    }
}

#[test]
fn reset_second_physically_pending_read_rejects_late_completion() {
    let mut fixture = Fixture::new();
    let mut owner = owner(fixture.fifo(), Ownership::Session);
    let mut driver = Driver::default();
    fixture.pending(
        driver
            .start(
                &mut owner,
                "f = io.acquire ()\nfirst = io.read f\nio.read f",
                None,
            )
            .unwrap(),
    );
    blocked(&owner);
    let first = fixture.complete();
    fixture.pending(driver.deliver(&mut owner, &first).unwrap());
    blocked(&owner);
    let reset = driver.reset(&mut owner).unwrap();
    assert_eq!(reset.cleanup, Cleanup::Pending);
    assert!(reset.active);
    assert_eq!(count(&reset, &Event::Returned), 1);
    assert_eq!(count(&reset, &Event::BufferRetired), 1);
    assert_eq!(count(&reset, &Event::Released), 0);
    let mut fresh = Fixture::new();
    let mut fresh_owner = self::owner(fresh.fifo(), Ownership::Session);
    fresh.pending(driver.start(&mut fresh_owner, READ, None).unwrap());
    blocked(&fresh_owner);
    let second = fixture.complete();
    assert_eq!(
        driver.deliver(&mut fresh_owner, &second).err(),
        Some(Refusal::Association)
    );
    assert_eq!(
        driver.deliver(&mut fresh_owner, &first).err(),
        Some(Refusal::Association)
    );
    assert_eq!(
        driver.start(&mut fresh_owner, "7", None).err(),
        Some(Refusal::Busy)
    );
    let status = owner.status();
    assert_eq!(status.cleanup, Cleanup::Closed);
    for event in [Event::Start, Event::Returned, Event::BufferRetired] {
        assert_eq!(count(&status, &event), 2);
    }
    assert_eq!(count(&status, &Event::Released), 1);
    assert_eq!(count(&status, &Event::Published), 1);
    success(&mut driver, &mut fresh_owner, &fresh.complete());
    fresh_owner.dispose().unwrap();
    retired(&fresh_owner.status());
    println!("SECOND RESET TERMINAL {status:?}");
}
