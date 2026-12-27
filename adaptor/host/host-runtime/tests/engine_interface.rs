use fipe_host_runtime::{
    time::ClockSource,
    work::{
        Context, Dimension, Host, IoGroups, Limits, OperationOptions, Progress,
        Refusal, ScopedProgress, Selection, TaskEnd, TimeGroups, Withheld,
    },
};
use fipe_library::library;
use fipe_library::library::time::SOURCES;
use fipe_value::value::Value;

fn selection() -> Selection<'static> {
    Selection {
        time: Some(TimeGroups::default()),
        ..Selection::default()
    }
}
fn context(imports: &str) -> Context {
    Context::new(&selection(), SOURCES, imports).unwrap()
}
fn host() -> Host {
    Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(100, 1_000_000_000).unwrap(),
    )
    .unwrap()
}
fn value(progress: Progress) -> Value {
    let Progress::Done(Ok(value)) = progress else {
        panic!("expected a completed pure expression");
    };
    value
}
const PURE: &str = "time.add (time.Duration 19) (time.Duration 23) | { Ok d => time.nanoseconds d, Err _ => 0 }";

#[test]
fn time_types_and_arithmetic_run_without_host_calls() {
    let mut context = context("use std.time");
    let mut host = host();
    let before = host.accounting().unwrap();
    let checked = context.prepare(PURE).unwrap();
    let (_, progress) = context.execute(&mut host, &checked, None).unwrap();
    assert_eq!(value(progress), Value::Int(42));
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(host.physical(), 0);
    assert!(context.prepare("time.duration 1").is_ok());
}

#[test]
fn time_types_and_arithmetic_run_in_scope_and_release_tasks() {
    let mut context = context("");
    let checked = context.prepare(&format!("use std.time\n{PURE}")).unwrap();
    let mut host = host();
    let before = host.accounting().unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let (task, mut progress) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    for _ in 0..1000 {
        if matches!(progress, ScopedProgress::Done(_)) {
            break;
        }
        progress = scope.observe(&mut host, &task).unwrap();
    }
    let ScopedProgress::Done(report) = progress else {
        panic!("pure task did not finish");
    };
    assert!(matches!(
        report.end,
        TaskEnd::Computed {
            value: Value::Int(42),
            ..
        }
    ));
    assert_eq!(report.publications, 1);
    assert_eq!(scope.accounting().live(Dimension::Tasks), 1);
    drop(scope);
    assert_eq!(host.accounting().unwrap(), before);
}

/// A type can be a list of itself, with no `Drop` between the layers of a
/// value. A scope lets go of those it keeps: in a `with` block around a call
/// that waits, as a result and as a reported `Err`. A debug build has no room
/// here for a frame for each of the 10,000 layers.
#[test]
fn a_scope_lets_go_of_a_list_of_itself_on_a_small_stack() {
    const DEEP: &str = "\
use std.time
type Nest: Vec<Nest> where (len self) < 5
none: Integer -> Nest = i => []
one: Nest -> Nest = l => [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] | fold l (a i => [a])
two: Nest -> Nest = l => [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] | fold l (a i => one a)
three: Nest -> Nest = l => [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] | fold l (a i => two a)
deep: Integer -> Nest = i => [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] | fold (none 0) (a i => three a)
wait: Integer -> Integer = i => time.sleep (time.Duration 1000) | { Ok _ => 1, Err _ => 0 }";
    let runs = || {
        let time = TimeGroups {
            timer: true,
            ..TimeGroups::default()
        };
        let selection = Selection {
            time: Some(time),
            ..Selection::default()
        };
        let mut context = Context::new(&selection, SOURCES, DEEP).unwrap();
        for source in [
            "with nest (deep 0) { wait 1 }",
            "deep 0",
            "{ r: Result<Integer, Nest> = Err (deep 0)\nr }",
        ] {
            let mut limits = Limits::default();
            limits.fuel = u64::MAX;
            let clock = ClockSource::custom(100, 1_000_000_000).unwrap();
            let mut host =
                Host::with_clock_source(limits.clone(), clock).unwrap();
            host.grant_time(time);
            let mut scope = host.scope(limits).unwrap();
            let checked = context.prepare(source).unwrap();
            let (task, mut progress) = scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::None,
                )
                .unwrap();
            while matches!(progress, ScopedProgress::Yielded) {
                progress = scope.observe(&mut host, &task).unwrap();
            }
            if let ScopedProgress::Done(report) = progress {
                let TaskEnd::Computed { value, .. } = report.end else {
                    panic!("{source}: {:?}", report.end)
                };
                value.release();
                let reported = scope.report_err(&mut host, &task);
                assert_eq!(reported.is_ok(), source.contains("Err"));
            } else {
                assert_eq!(host.physical(), 1, "{source}");
            }
            drop(scope);
            drop(host);
        }
    };
    let small = std::thread::Builder::new().stack_size(512 * 1024);
    small.spawn(runs).unwrap().join().unwrap();
}

#[cfg(not(feature = "native-io"))]
#[test]
fn scope_stop_and_drive_without_operations() {
    use fipe_host_runtime::work::Join;

    let mut context = context("use std.time");
    let checked = context.prepare(PURE).unwrap();
    let mut host = host();
    let retirement = host.retirement();
    let before = host.accounting().unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let (task, progress) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    assert!(matches!(progress, ScopedProgress::Yielded));
    assert_eq!(scope.status().physical, 0);
    assert_eq!(scope.cancel(&mut host).err(), Some(Refusal::Grant));
    host.grant_cancel(true);
    let requested = scope.cancel(&mut host).unwrap();
    assert!(requested.closed);
    assert_eq!((requested.tasks, requested.physical), (1, 0));

    scope.drive(&mut host).unwrap();
    let ScopedProgress::Done(report) = scope.observe(&mut host, &task).unwrap()
    else {
        panic!("cancelled task did not finish");
    };
    assert!(matches!(report.end, TaskEnd::Cancelled { .. }));
    assert_eq!(report.publications, 1);
    let stopped = scope.close(&mut host).unwrap();
    assert!(stopped.closed && stopped.failures.is_empty());
    assert_eq!((stopped.tasks, stopped.physical), (0, 0));
    assert!(
        matches!(scope.join(&mut host).unwrap(), Join::Done(status) if status == stopped)
    );

    assert_eq!((host.physical(), retirement.physical()), (0, 0));
    for drive in [host.drive(), retirement.drive()] {
        assert_eq!((drive.pending, drive.retired, drive.published), (0, 0, 0));
    }
    assert!(context.reset(&mut host).unwrap().is_empty());
    drop(scope);
    assert_eq!(host.accounting().unwrap(), before);
}

#[test]
fn every_time_effect_refuses_before_calls_or_accounting() {
    let mut context = context("use std.time");
    let mut host = host();
    let mut scope = host.scope(Limits::default()).unwrap();
    for source in [
        "time.monotonic_now ()",
        "time.now ()",
        "time.wall_now ()",
        "time.sleep (time.Duration 0)",
        "time.sleep (time.Duration 10)",
        "a => time.elapsed a a",
    ] {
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
        assert_eq!(scope.accounting().live(Dimension::Tasks), 0);
        assert_eq!(host.physical(), 0);
    }
}

#[test]
fn unknown_sources_refuse_at_construction_and_preparation() {
    assert_eq!(
        Context::new(&selection(), SOURCES, "use missing").err(),
        Some(Refusal::Source)
    );
    let mut context = context("");
    assert_eq!(
        context.prepare("use missing\n42").err(),
        Some(Refusal::Source)
    );
    let checked = context.prepare(&format!("use std.time\n{PURE}")).unwrap();
    let (_, progress) = context.execute(&mut host(), &checked, None).unwrap();
    assert_eq!(value(progress), Value::Int(42));
}

#[test]
fn known_sources_are_reused_and_duplicate_names_refuse() {
    const DUPLICATES: &[library::Source<'static>] = &[SOURCES[0], SOURCES[0]];
    let mut context = context("use std.time");
    let mut host = host();
    for _ in 0..2 {
        let checked = context
            .prepare("use std.time\ntime.nanoseconds (time.Duration 42)")
            .unwrap();
        assert_eq!(
            value(context.execute(&mut host, &checked, None).unwrap().1),
            Value::Int(42)
        );
    }
    assert_eq!(
        Context::new(&selection(), DUPLICATES, "").err(),
        Some(Refusal::Source)
    );
}

#[test]
fn compiled_facets_can_be_selected_and_uncompiled_facets_refuse() {
    for (selection, compiled, reason) in [
        (
            Selection {
                work: Some(Withheld(&[])),
                ..Selection::default()
            },
            cfg!(feature = "native-io"),
            "app.work requires native-io",
        ),
        (
            Selection {
                data: Some(Withheld(&[])),
                ..Selection::default()
            },
            cfg!(feature = "data"),
            "app.data requires data",
        ),
        (
            Selection {
                io: Some(IoGroups::default()),
                ..Selection::default()
            },
            cfg!(feature = "native-io"),
            "io requires native-io",
        ),
    ] {
        let result = Context::new(&selection, &[], "");
        if compiled {
            assert!(result.is_ok());
        } else {
            assert_eq!(result.err(), Some(Refusal::Selection(reason)));
        }
    }
}

#[test]
fn reset_retains_selected_facets_sources_and_imports() {
    let mut context = context("use std.time");
    let mut host = host();
    let old = context.prepare(PURE).unwrap();
    context.reset(&mut host).unwrap();
    assert_eq!(
        context.execute(&mut host, &old, None).err(),
        Some(Refusal::Context)
    );
    let new = context.prepare(PURE).unwrap();
    assert_eq!(
        value(context.execute(&mut host, &new, None).unwrap().1),
        Value::Int(42)
    );
    let effect = context.prepare("time.now ()").unwrap();
    assert_eq!(
        context.execute(&mut host, &effect, None).err(),
        Some(Refusal::Member)
    );
}

#[test]
fn unselected_time_declarations_are_absent() {
    assert_eq!(
        Context::new(&Selection::default(), SOURCES, "use std.time").err(),
        Some(Refusal::Source)
    );
}

#[cfg(feature = "native-io")]
mod io {
    use super::*;
    use fipe_library::library::{io::IO, time::TIME, Source};

    const IO_ONLY: &[Source<'static>] = &[
        Source {
            name: "std",
            text: "pub use self.io",
            dependencies: &["std.io"],
        },
        IO,
    ];
    const WITH_TIME: &[Source<'static>] = &[
        Source {
            name: "std",
            text: "pub use self.time\npub use self.io",
            dependencies: &["std.time", "std.io"],
        },
        TIME,
        IO,
    ];
    const ALL: IoGroups = IoGroups {
        streams: true,
        standard: true,
    };
    const DATA: &str = "io.Error { kind: io.Limit io.Requests, progress: io.None, message: \"m\" } | { e => if e.kind == (io.Limit io.Requests) { 7 } else { 0 } }";
    const MEMBERS: [&str; 9] = [
        "r b => io.read r 1 b",
        "w b => io.write w [0] b",
        "w b => io.flush w b",
        "w b => io.write_all w [0] b",
        "r b => io.read_exact r 1 b",
        "io.stdin ()",
        "io.stdout ()",
        "io.stderr ()",
        "io.budget ()",
    ];

    fn with_time() -> Context {
        Context::new(
            &Selection {
                time: Some(TimeGroups::default()),
                io: Some(ALL),
                ..Selection::default()
            },
            WITH_TIME,
            "use std.time\nuse std.io",
        )
        .unwrap()
    }

    #[test]
    fn io_installs_and_is_absent_when_unselected() {
        for groups in [IoGroups::default(), ALL] {
            let mut context = Context::new(
                &Selection {
                    io: Some(groups),
                    ..Selection::default()
                },
                IO_ONLY,
                "use std.io",
            )
            .unwrap();
            let checked = context.prepare(DATA).unwrap();
            let (_, progress) =
                context.execute(&mut host(), &checked, None).unwrap();
            assert_eq!(value(progress), Value::Int(7));
        }
        for selection in [Selection::default(), selection()] {
            assert_eq!(
                Context::new(&selection, IO_ONLY, "use std.io").err(),
                Some(Refusal::Source)
            );
        }
    }

    #[test]
    fn every_io_member_refuses_before_calls_or_accounting() {
        let mut context = with_time();
        let mut host = host();
        let mut scope = host.scope(Limits::default()).unwrap();
        // Resources come from parameters, so only the member is reachable.
        for source in MEMBERS {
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
            assert_eq!(scope.accounting().live(Dimension::Tasks), 0);
            assert_eq!(host.physical(), 0);
        }
    }

    #[test]
    fn io_coexists_with_time_and_reset_keeps_the_selection() {
        let mut context = with_time();
        let mut host = host();
        let old = context.prepare(DATA).unwrap();
        context.reset(&mut host).unwrap();
        assert_eq!(
            context.execute(&mut host, &old, None).err(),
            Some(Refusal::Context)
        );
        for (source, expected) in [(PURE, 42), (DATA, 7)] {
            let checked = context.prepare(source).unwrap();
            let (_, progress) =
                context.execute(&mut host, &checked, None).unwrap();
            assert_eq!(value(progress), Value::Int(expected), "{source}");
        }
        for source in ["io.stdout ()", "time.now ()"] {
            let effect = context.prepare(source).unwrap();
            assert_eq!(
                context.execute(&mut host, &effect, None).err(),
                Some(Refusal::Member),
                "{source}"
            );
        }
    }
}
