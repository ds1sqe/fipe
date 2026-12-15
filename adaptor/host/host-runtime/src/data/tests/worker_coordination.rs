use super::super::*;
use super::support::*;
use crate::work::{Context, Host, Progress};
use fipe_value::value::Value;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Injection {
    None,
    Spawn,
    Prepare,
    Provider,
    Panic,
    MissingRead,
    Parent,
    ParentPanic,
}
enum Command {
    Go,
    Read,
    Store(i64),
    Abort,
}
enum Report {
    Ready,
    Read(i64),
    Stored,
    Done { calls: usize, sum: i128 },
    Failed(String),
}
#[derive(Default, Debug)]
struct Census {
    started: usize,
    exited: usize,
    joined: usize,
    failures: usize,
    tids: Vec<String>,
    contexts: Vec<usize>,
    sources: Vec<String>,
}
struct Exit(Arc<Mutex<Census>>);
impl Drop for Exit {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .exited += 1;
    }
}
struct Worker {
    command: Option<Sender<Command>>,
    report: Receiver<Report>,
    join: Option<JoinHandle<std::result::Result<(), String>>>,
}
struct Rescue {
    workers: Vec<Worker>,
    abort: Arc<AtomicBool>,
    census: Arc<Mutex<Census>>,
}
impl Rescue {
    fn new(census: Arc<Mutex<Census>>) -> Self {
        Self {
            workers: vec![],
            abort: Arc::new(AtomicBool::new(false)),
            census,
        }
    }
    fn finish(&mut self) -> std::result::Result<(), String> {
        self.abort.store(true, Ordering::Release);
        for w in &mut self.workers {
            if let Some(tx) = w.command.take() {
                let _ = tx.send(Command::Abort);
            }
        }
        let mut failure = None;
        for w in &mut self.workers {
            if let Some(join) = w.join.take() {
                let result = join.join();
                let mut census = self
                    .census
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                census.joined += 1;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        census.failures += 1;
                        failure.get_or_insert(e);
                    }
                    Err(_) => {
                        census.failures += 1;
                        failure.get_or_insert_with(|| "worker panic".into());
                    }
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
    fn send(
        &self,
        index: usize,
        command: Command,
    ) -> std::result::Result<(), String> {
        self.workers[index]
            .command
            .as_ref()
            .ok_or("retired sender")?
            .send(command)
            .map_err(|_| "worker command disconnected".into())
    }
    fn recv(
        &self,
        index: usize,
        wait: Duration,
    ) -> std::result::Result<Report, String> {
        match self.workers[index].report.recv_timeout(wait) {
            Ok(Report::Failed(e)) => Err(e),
            Ok(r) => Ok(r),
            Err(e) => Err(format!("worker{index} report {e}")),
        }
    }
}
impl Drop for Rescue {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
fn expected(n: usize) -> std::result::Result<i64, String> {
    if n == 0 {
        return Err("zero rounds".into());
    }
    n.checked_mul(10)
        .and_then(|n| i64::try_from(n).ok())
        .ok_or_else(|| "10*N overflow before spawn".into())
}
fn checked_value(
    c: &mut Context,
    h: &mut Host,
    p: &crate::work::Checked,
    input: Option<Value>,
) -> std::result::Result<Value, String> {
    match c
        .execute(h, p, input)
        .map_err(|e| format!("execute {e:?}"))?
        .1
    {
        Progress::Done(Ok(v)) => Ok(v),
        Progress::Done(Err(f)) => Err(format!(
            "provider {:?} source={:?}",
            f.reason,
            &c.source()[f.span.start..f.span.end]
        )),
        Progress::Metadata(_) => panic!("unexpected metadata request"),
        Progress::Pending(_) => Err("unexpected asynchronous data".into()),
    }
}
fn worker_body(
    settings: (usize, usize, bool, Injection),
    attachment: Attachment,
    commands: &Receiver<Command>,
    reports: &Sender<Report>,
    abort: &AtomicBool,
    census: &Arc<Mutex<Census>>,
) -> std::result::Result<(), String> {
    let (index, n, negative, injection) = settings;
    let _exit = Exit(census.clone());
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default())
        .map_err(|e| format!("bounded Host {e:?}"))?;
    h.register_data("shared", attachment)
        .map_err(|e| format!("registration {e:?}"))?;
    let source = if negative {
        "data.get (data.record \"shared\")"
    } else {
        "data.fetch_add (data.record \"shared\") 1"
    };
    {
        let mut v = census.lock().unwrap();
        v.tids.push(native_tid());
        v.contexts.push(&raw const c as usize);
        v.sources.push(source.into());
    }
    let p = c
        .prepare(if injection == Injection::Prepare && index == 3 {
            "data.not_a_member"
        } else {
            source
        })
        .map_err(|e| format!("prepare {e:?}"))?;
    let setter = if negative {
        Some(
            c.prepare("x => data.set (data.record \"shared\") x")
                .map_err(|e| format!("prepare setter {e:?}"))?,
        )
    } else {
        None
    };
    reports
        .send(Report::Ready)
        .map_err(|_| "parent disconnected")?;
    let command = commands
        .recv_timeout(WAIT)
        .map_err(|e| format!("wait Go {e}"))?;
    if abort.load(Ordering::Acquire) || matches!(command, Command::Abort) {
        return Ok(());
    }
    if !matches!(command, Command::Go) {
        return Err("expected Go".into());
    }
    let mut sum = 0i128;
    for round in 0..n {
        if abort.load(Ordering::Acquire) {
            return Ok(());
        }
        if negative {
            match commands
                .recv_timeout(WAIT)
                .map_err(|e| format!("wait read {e}"))?
            {
                Command::Read => {}
                Command::Abort => return Ok(()),
                _ => return Err("expected read command".into()),
            }
            if abort.load(Ordering::Acquire) {
                return Ok(());
            }
            assert!(
                !(index == 3 && round == 0 && injection == Injection::Panic),
                "injected worker panic before checked read"
            );
            let Value::Int(observed) = checked_value(&mut c, &mut h, &p, None)?
            else {
                return Err("noninteger read".into());
            };
            if !(index == 3
                && round == 0
                && injection == Injection::MissingRead)
            {
                reports
                    .send(Report::Read(observed))
                    .map_err(|_| "parent disconnected")?;
            }
            match commands
                .recv_timeout(WAIT)
                .map_err(|e| format!("wait store {e}"))?
            {
                Command::Store(n) => {
                    if abort.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if n != observed
                        .checked_add(1)
                        .ok_or("negative control overflow")?
                    {
                        return Err("parent changed checked observation".into());
                    }
                    assert_eq!(
                        checked_value(
                            &mut c,
                            &mut h,
                            setter.as_ref().unwrap(),
                            Some(Value::Int(n))
                        )?,
                        Value::Unit
                    );
                }
                Command::Abort => return Ok(()),
                _ => return Err("expected store command".into()),
            }
            reports
                .send(Report::Stored)
                .map_err(|_| "parent disconnected")?;
        } else {
            let Value::Int(old) = checked_value(&mut c, &mut h, &p, None)?
            else {
                return Err("noninteger atomic result".into());
            };
            sum += i128::from(old);
        }
    }
    let work = h.accounting().map_err(|e| format!("{e:?}"))?;
    for dimension in [
        Dimension::Tasks,
        Dimension::PhysicalJobs,
        Dimension::Backings,
        Dimension::BackingBytes,
        Dimension::Views,
        Dimension::CopyBytes,
        Dimension::InputBytes,
        Dimension::OutputBytes,
        Dimension::HandoffBytes,
        Dimension::DeliveryBytes,
        Dimension::CopiedBytes,
        Dimension::InFlightBytes,
        Dimension::NativeWrittenBytes,
        Dimension::Requests,
    ] {
        if work.used(dimension) != 0 {
            return Err(format!(
                "data operation charged unrelated Work {dimension:?}"
            ));
        }
    }
    reports
        .send(Report::Done { calls: n, sum })
        .map_err(|_| "parent disconnected")?;
    Ok(())
}
fn cohort(
    p: &SharedRecord,
    n: usize,
    negative: bool,
    reorder: bool,
    injection: Injection,
    census: Arc<Mutex<Census>>,
) -> std::result::Result<(i128, usize), String> {
    let total = expected(n)?;
    // Installed before the first fallible attachment/spawn; all returns rescue every started worker.
    let mut rescue = Rescue::new(census);
    let mut controls = vec![];
    for index in 0..10 {
        if index == 3 && injection == Injection::Spawn {
            return Err("injected partial-spawn refusal".into());
        }
        let (attachment, control) = p
            .attach(DataGrants::default())
            .map_err(|e| format!("attach {e:?}"))?;
        controls.push(control);
        let (tx, commands) = mpsc::channel();
        let (reports, rx) = mpsc::channel();
        let abort = rescue.abort.clone();
        let count = rescue.census.clone();
        let join = thread::Builder::new()
            .name(format!("checked-data-{index}"))
            .spawn(move || {
                let result = worker_body(
                    (index, n, negative, injection),
                    attachment,
                    &commands,
                    &reports,
                    &abort,
                    &count,
                );
                drop(commands);
                if let Err(e) = &result {
                    let _ = reports.send(Report::Failed(e.clone()));
                }
                result
            })
            .map_err(|e| format!("spawn {e}"))?;
        rescue.workers.push(Worker {
            command: Some(tx),
            report: rx,
            join: Some(join),
        });
        rescue.census.lock().unwrap().started += 1;
    }
    for i in 0..10 {
        if !matches!(rescue.recv(i, WAIT)?, Report::Ready) {
            return Err("expected readiness".into());
        }
    }
    for (i, control) in controls.iter().enumerate() {
        control
            .set(if injection == Injection::Provider && i == 3 {
                DataGrants {
                    read: true,
                    write: true,
                    schema: true,
                    atomic: false,
                }
            } else {
                full()
            })
            .map_err(|e| format!("enable {e:?}"))?;
    }
    for i in 0..10 {
        rescue.send(i, Command::Go)?;
    }
    if negative {
        for round in 0..n {
            for i in 0..10 {
                rescue.send(i, Command::Read)?;
            }
            let mut observed = [0; 10];
            for (i, slot) in observed.iter_mut().enumerate() {
                let wait = if injection == Injection::MissingRead && i == 3 {
                    Duration::from_millis(200)
                } else {
                    WAIT
                };
                let Report::Read(value) = rescue.recv(i, wait)? else {
                    return Err("expected checked read".into());
                };
                if usize::try_from(value).ok() != Some(round) {
                    return Err(format!("round{round} worker{i} read{value}"));
                }
                *slot = value;
            }
            assert!(
                injection != Injection::ParentPanic,
                "injected parent panic before store release"
            );
            if injection == Injection::Parent {
                return Err(
                    "injected parent failure before store release".into()
                );
            }
            for (i, value) in observed.iter().enumerate() {
                rescue.send(
                    i,
                    Command::Store(
                        value.checked_add(1).ok_or("parent add overflow")?,
                    ),
                )?;
            }
            for i in 0..10 {
                if !matches!(rescue.recv(i, WAIT)?, Report::Stored) {
                    return Err("expected checked store".into());
                }
            }
        }
    }
    let mut done = [false; 10];
    let mut sum = 0i128;
    let mut middle_reorders = 0;
    let start = std::time::Instant::now();
    let mut order = false;
    while done.iter().any(|x| !x) {
        if start.elapsed() > WAIT {
            return Err("completion timeout requests rescue".into());
        }
        if reorder {
            let adds = p
                .status()
                .map_err(|e| format!("status {e:?}"))?
                .successful_fetch_adds();
            order = !order;
            p.reorder(if order {
                FieldOrder::TagCounter
            } else {
                FieldOrder::CounterTag
            })
            .map_err(|e| format!("reorder {e:?}"))?;
            if adds > 0 && adds < total.cast_unsigned() {
                middle_reorders += 1;
            }
        }
        for (i, finished) in done.iter_mut().enumerate() {
            if !*finished {
                match rescue.workers[i].report.try_recv() {
                    Ok(Report::Done {
                        calls,
                        sum: checksum,
                    }) => {
                        if calls != n {
                            return Err("wrong invocation count".into());
                        }
                        sum += checksum;
                        *finished = true;
                    }
                    Ok(Report::Failed(e)) => return Err(e),
                    Ok(_) => return Err("unexpected completion report".into()),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Err(format!("worker{i} disconnected"))
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        thread::yield_now();
    }
    rescue.finish()?;
    Ok((sum, middle_reorders))
}
fn successful_cohort(n: usize, negative: bool, reorder: bool) {
    let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
    let book = p.0.book.clone();
    let (a, _) = p.attach(full()).unwrap();
    let mut c = Context::default();
    let mut h = Host::default();
    h.register_data("r", a).unwrap();
    let old_field =
        run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
    let old_schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    let census = Arc::new(Mutex::new(Census::default()));
    let (checksum, middle) =
        cohort(&p, n, negative, reorder, Injection::None, census.clone())
            .unwrap();
    let want = if negative {
        i64::try_from(n).unwrap()
    } else {
        expected(n).unwrap()
    };
    let physical = physical(&p);
    assert_eq!(physical.1, [want, 7]);
    let status = p.status().unwrap();
    assert_eq!(status.successful_reads(), (10 * n) as u64);
    assert_eq!(status.successful_writes(), (10 * n) as u64);
    assert_eq!(
        status.successful_fetch_adds(),
        if negative { 0 } else { (10 * n) as u64 }
    );
    assert_eq!(status.lifetime_attachments(), 11);
    if !negative {
        let total = i128::from(want);
        assert_eq!(checksum, total * (total - 1) / 2);
    }
    if reorder {
        assert!(middle > 0);
    }
    refusal(apply(&mut c, &mut h, "data.read", old_field), "Stale");
    if reorder {
        assert_eq!(h.data_schema(&old_schema).err(), Some(DataError::Stale));
    }
    let count = census.lock().unwrap();
    assert_eq!(
        (count.started, count.exited, count.joined, count.failures),
        (10, 10, 10, 0)
    );
    let tids: std::collections::BTreeSet<_> = count.tids.iter().collect();
    assert_eq!(tids.len(), 10);
    let contexts: std::collections::BTreeSet<_> =
        count.contexts.iter().collect();
    assert_eq!(contexts.len(), 10);
    assert_eq!(count.sources.len(), 10);
    println!("ten actual owner-thread VMs pid={} n={n} negative={negative} counter={want} tag7 checksum={checksum} interleaved_reorders={middle} bytes={:?} native={count:?}",std::process::id(),physical.0);
    drop(count);
    drop(h);
    drop(c);
    drop(p);
    assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
    assert_eq!(Ledger::accounting(&book).live(Dimension::Views), 0);
    assert_eq!(Ledger::accounting(&book).live(Dimension::CopyBytes), 0);
}
#[test]
fn ten_checked_atomic_owner_threads_reach_10000() {
    successful_cohort(1000, false, false);
}
#[test]
fn ten_checked_get_set_owner_threads_deterministically_reach_1000() {
    successful_cohort(1000, true, false);
}
#[test]
fn ten_checked_atomic_threads_with_physical_schema_reorder_reach_10000() {
    successful_cohort(1000, false, true);
}
#[test]
fn one_round_and_overflow_configuration_are_checked_before_spawn() {
    successful_cohort(1, false, false);
    let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
    let census = Arc::new(Mutex::new(Census::default()));
    assert!(cohort(
        &p,
        usize::MAX,
        false,
        false,
        Injection::None,
        census.clone()
    )
    .is_err());
    assert!(
        cohort(&p, 0, false, false, Injection::None, census.clone()).is_err()
    );
    assert_eq!(census.lock().unwrap().started, 0);
    assert_eq!(p.status().unwrap().lifetime_attachments(), 0);
    assert_eq!(physical(&p).1, [0, 7]);
}
#[test]
fn every_injected_coordination_failure_aborts_wakes_and_joins_all_started_workers(
) {
    for injection in [
        Injection::Spawn,
        Injection::Prepare,
        Injection::Provider,
        Injection::Panic,
        Injection::MissingRead,
        Injection::Parent,
    ] {
        let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
        let book = p.0.book.clone();
        let census = Arc::new(Mutex::new(Census::default()));
        let result = cohort(
            &p,
            3,
            matches!(
                injection,
                Injection::Panic | Injection::MissingRead | Injection::Parent
            ),
            false,
            injection,
            census.clone(),
        );
        assert!(result.is_err(), "{injection:?}");
        let count = census.lock().unwrap();
        assert_eq!(
            count.started,
            if injection == Injection::Spawn { 3 } else { 10 }
        );
        assert_eq!(count.started, count.exited);
        assert_eq!(count.started, count.joined);
        println!("rescue {injection:?} result={result:?} native={count:?}");
        drop(count);
        drop(p);
        assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
    }
}

#[test]
fn parent_panic_before_store_unwinds_guard_and_joins_every_worker() {
    let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
    let book = p.0.book.clone();
    let census = Arc::new(Mutex::new(Census::default()));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cohort(&p, 3, true, false, Injection::ParentPanic, census.clone())
    }));
    assert!(result.is_err());
    let count = census.lock().unwrap();
    assert_eq!((count.started, count.exited, count.joined), (10, 10, 10));
    println!("parent panic rescued all native={count:?}");
    drop(count);
    drop(p);
    assert_eq!(Ledger::accounting(&book).live(Dimension::Backings), 0);
}
