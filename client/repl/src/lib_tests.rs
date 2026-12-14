use super::*;
use fipe_admit::admit::{
    CheckedDeclarations, Entry, Profile, ProfileLimits, RunError, Transport,
};
use fipe_embed::embed::Reply;
use fipe_value::value;
use std::sync::atomic::{AtomicUsize, Ordering};
static WRITES: AtomicUsize = AtomicUsize::new(0);
std::thread_local! { static DISPOSAL: std::cell::RefCell<Vec<Out>> = const {std::cell::RefCell::new(Vec::new())}; }
pub(super) fn record(out: &Out) {
    DISPOSAL.with(|trace| trace.borrow_mut().push(out.clone()));
}
fn trace() -> Vec<Out> {
    DISPOSAL.with(|trace| core::mem::take(&mut *trace.borrow_mut()))
}

fn fail(_: &[u8]) -> Result<(), ()> {
    WRITES.fetch_add(1, Ordering::SeqCst);
    Err(())
}
fn good(_: &[u8]) -> Result<(), ()> {
    Ok(())
}
#[test]
fn output_latch_stops_later_fragments() {
    WRITES.store(0, Ordering::SeqCst);
    let mut output = Output::new(fail);
    let mut last = b'x';
    assert!(
        write_edited(&mut output, b"bodyprompt", "prompt", &mut last).is_err()
    );
    assert!(output.write(b"later").is_err());
    assert_eq!(WRITES.load(Ordering::SeqCst), 1);
}
/// A host whose every call is counted and answered `reply`; `around`
/// fails once a call was made when `fatal`.
struct Fixture {
    calls: usize,
    fatal: bool,
    reply: Reply,
}
fn profile(
    checked_declarations: CheckedDeclarations,
) -> Result<Profile<'static, Fixture, Reply>, RunError> {
    let entries = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|member| {
            Entry::new(member, Transport::Value, |host: &mut Fixture, _| {
                host.calls += 1;
                host.reply.clone()
            })
        })
        .collect();
    Profile::new(checked_declarations, entries, ProfileLimits::default())
}
const AROUND: Hooks<Fixture> = Hooks {
    around: Some(around),
    parking: None,
};
fn around(host: &mut Fixture) -> Result<(), String> {
    if host.fatal && host.calls > 0 {
        Err(String::from("transport"))
    } else {
        Ok(())
    }
}
fn hosted(fatal: bool, reply: Reply) -> (Repl<Fixture>, VecDeque<Out>) {
    let host = Fixture {
        calls: 0,
        fatal,
        reply,
    };
    let mut repl = Repl::with_host(host, profile);
    let outs = repl
        .host_sources("fixture", &[("commands", "pub touch: Integer")])
        .unwrap();
    let mut outs = VecDeque::from(outs);
    act(
        &mut repl,
        &mut outs,
        None,
        &Hooks::NONE,
        &mut Output::new(good),
    )
    .unwrap();
    (repl, outs)
}
#[test]
fn output_fatal_callback_closes_before_buffered_effect() {
    let (mut repl, mut outs) =
        hosted(true, Reply::Value(Err(String::from("transport"))));
    outs.extend(repl.feed(b"touch\n\ntouch\n\n"));
    assert!(
        act(&mut repl, &mut outs, None, &AROUND, &mut Output::new(good))
            .is_err()
    );
    assert_eq!(repl.host_mut().calls, 1);
    assert!(outs.iter().any(|out| matches!(
        out,
        Out::End {
            result: fipe_repl_core::RunEnd::Fault(_),
            ..
        }
    )));
    dispose(&mut repl, &mut outs, None);
    assert!(repl.close().unwrap().is_empty());
}
/// A failure before a call keeps the host from answering it.
#[test]
fn output_failure_before_a_call_keeps_its_effect() {
    let (mut repl, mut outs) = hosted(false, Reply::Value(Err("x".into())));
    repl.host_mut().fatal = true;
    repl.host_mut().calls = 1;
    outs.extend(repl.feed(b"touch\n\n"));
    assert!(
        act(&mut repl, &mut outs, None, &AROUND, &mut Output::new(good))
            .is_err()
    );
    assert_eq!(repl.host_mut().calls, 1);
    dispose(&mut repl, &mut outs, None);
}
#[test]
fn output_write_failure_cancels_queued_start() {
    let (mut repl, mut outs) = hosted(false, Reply::Value(Err("x".into())));
    outs.push_back(Out::Write(b"fail".to_vec()));
    outs.extend(repl.feed(b"touch\n\n"));
    assert!(
        act(&mut repl, &mut outs, None, &AROUND, &mut Output::new(fail))
            .is_err()
    );
    assert!(outs.iter().any(|out| matches!(out, Out::Start { .. })));
    dispose(&mut repl, &mut outs, None);
    assert!(repl.close().unwrap().is_empty());
}
#[test]
fn output_recoverable_reply_keeps_later_call() {
    let (mut repl, mut outs) =
        hosted(false, Reply::Value(Err(String::from("ordinary"))));
    outs.extend(repl.feed(b"touch\n\ntouch\n\n"));
    assert!(
        act(&mut repl, &mut outs, None, &AROUND, &mut Output::new(good))
            .unwrap()
    );
    assert_eq!(repl.host_mut().calls, 2);
    dispose(&mut repl, &mut outs, None);
}
#[test]
fn output_dispose_preserves_busy_end_and_reset_without_next_start() {
    let one = Reply::Value(Ok(value::Value::Int(1)));
    let (mut repl, mut outs) = hosted(false, one.clone());
    outs.extend(repl.feed(b"touch\n\ntouch\n\n"));
    let start = outs
        .iter()
        .find_map(|out| {
            if let Out::Start { resume, .. } = out {
                Some(resume.clone())
            } else {
                None
            }
        })
        .unwrap();
    outs = VecDeque::from(repl.resume(&start).unwrap());
    let call = outs
        .iter()
        .find_map(|out| {
            if let Out::Call { id } = out {
                Some(id.clone())
            } else {
                None
            }
        })
        .unwrap();
    outs = VecDeque::from(repl.answer(&call).unwrap());
    assert!(outs.iter().any(|out| matches!(
        out,
        Out::End {
            result: fipe_repl_core::RunEnd::Success,
            ..
        }
    )));
    trace();
    let original = outs
        .iter()
        .find_map(|out| {
            if let Out::End {
                run,
                result,
                resume,
            } = out
            {
                Some((run.clone(), result.clone(), resume.clone()))
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(repl.close(), Err(fipe_repl_core::DriveError::Busy));
    assert!(outs.iter().any(|out|matches!(out,Out::End{run,result,resume} if (run,result,resume)==(&original.0,&original.1,&original.2))));
    dispose(&mut repl, &mut outs, None);
    assert!(repl.resume(&original.2).is_err());
    let terminals = trace();
    assert!(matches!(
        &terminals[..],
        [
            Out::End {
                result: fipe_repl_core::RunEnd::Success,
                ..
            },
            Out::End {
                result: fipe_repl_core::RunEnd::Abandoned,
                ..
            },
            Out::Reset {
                reason: fipe_repl_core::ResetReason::Exit,
                ..
            }
        ]
    ));
    assert!(repl.close().unwrap().is_empty());
    let (mut repl, mut outs) = hosted(false, one);
    outs.extend(repl.feed(b"retained = 1\n\n"));
    act(
        &mut repl,
        &mut outs,
        None,
        &Hooks::NONE,
        &mut Output::new(good),
    )
    .unwrap();
    trace();
    outs.extend(
        repl.host_sources("replacement", &[("commands", "pub next: Integer")])
            .unwrap(),
    );
    assert!(outs.iter().any(|out| matches!(
        out,
        Out::Reset {
            reason: fipe_repl_core::ResetReason::HostReplacement,
            ..
        }
    )));
    dispose(&mut repl, &mut outs, None);
    let terminals = trace();
    assert!(matches!(
        &terminals[..],
        [
            Out::Reset {
                reason: fipe_repl_core::ResetReason::HostReplacement,
                ..
            },
            Out::End {
                result: fipe_repl_core::RunEnd::Abandoned,
                ..
            },
            Out::Reset {
                reason: fipe_repl_core::ResetReason::Exit,
                ..
            }
        ]
    ));
    assert!(repl.close().unwrap().is_empty());
}
#[test]
#[ignore = "requires a live PTY and FIPE_OUTPUT_WORKER"]
fn output_pty_worker() {
    if std::env::var_os("FIPE_OUTPUT_WORKER").is_none() {
        return;
    }
    fn worker_fail(_: &[u8]) -> Result<(), ()> {
        assert!(platform::saved());
        platform::write(b"RAW-READY").unwrap();
        let mut byte = [0u8; 1];
        assert_eq!(platform::read(&mut byte), Ok(1));
        Err(())
    }
    assert!(platform::terminal());
    assert!(
        run_unhosted(&Options::default(), &mut Output::new(worker_fail))
            .is_err()
    );
    assert!(!platform::saved());
    platform::exit(2);
}
#[test]
fn output_linux_progress() {
    let original = b"abcd";
    let mut bytes = original.as_slice();
    advance_write(&mut bytes, 2).unwrap();
    assert_eq!(bytes, b"cd");
    advance_write(&mut bytes, -4).unwrap();
    assert_eq!(bytes, b"cd");
    assert!(advance_write(&mut bytes, 0).is_err());
    assert!(advance_write(&mut bytes, -32).is_err());
    assert!(advance_write(&mut bytes, 3).is_err());
}
