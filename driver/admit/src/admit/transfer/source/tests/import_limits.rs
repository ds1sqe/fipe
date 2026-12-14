extern crate std;
use super::super::*;
use crate::admit::transfer;
use crate::admit::{
    CheckedMachine, CheckedSession, Limits, ProducerLimits, Profile,
    ProfileLimits, RunLimits, TransferLimits,
};
use crate::embed::Outcome;
use crate::infer::catalog::CheckedDeclarations;
use crate::value::Value;

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one transactional scenario compares both catalogs and a later ordinary run"
)]
fn failed_copies_and_staged_proof_leave_source_values_fuel_and_stamps() {
    fn stamps(code: &crate::admit::Executable) -> Vec<(usize, Rc<()>)> {
        let mut meter = transfer::new(TransferLimits::default()).unwrap();
        let tables = code.0.catalog.tables.borrow();
        tables
            .resource_cache
            .transfer_snapshot(tables.meanings.len(), &mut meter)
            .unwrap()
    }
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("io", "pub type resource File").unwrap();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let profile = Rc::new(
        Profile::<(), ()>::new(
            checked_declarations,
            Vec::new(),
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(first)) = session.line("use io\nkeep: io.File -> io.File = x => x\nf: Integer -> Integer = n => n + 1\nf") else { panic!("resource description and retained callable") };
    assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    let mut twin = CheckedMachine::new(Rc::clone(&profile), None);
    let _ = machine
        .run(first.executable().unwrap(), RunLimits::default())
        .unwrap();
    let _ = twin
        .run(first.executable().unwrap(), RunLimits::default())
        .unwrap();
    let Outcome::Done(Ok(second)) = session.line("f") else {
        panic!("second genuine catalog")
    };
    assert!(
        second.diagnostics().is_empty(),
        "{:?}",
        second.diagnostics()
    );
    let _ = machine
        .run(second.executable().unwrap(), RunLimits::default())
        .unwrap();
    let _ = twin
        .run(second.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let Value::Function(function) = &root.value else {
        panic!("retained function")
    };
    let address = Rc::as_ptr(function);
    let before = [
        stamps(first.executable().unwrap()),
        stamps(second.executable().unwrap()),
    ];
    assert!(!before[0].is_empty());
    let fuel = machine.machine.charged();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let failure = machine.export(
        &root,
        TransferLimits {
            allocations: 500_000,
            ..limits
        },
    );
    assert!(matches!(
        failure,
        Err(crate::admit::TransferError::LimitExceeded {
            bound: crate::admit::TransferBound::Allocations,
            ..
        })
    ));
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    let mut short = limits;
    short.run.members = 0;
    let Err(failure) =
        CheckedMachine::import(packet, Rc::clone(&profile), None, short)
    else {
        panic!("staged destination proof must pay members")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(
            error,
            crate::admit::TransferError::Run(
                crate::admit::RunError::LimitExceeded {
                    bound: crate::admit::RunBound::Members,
                    ..
                }
            )
        ),
        "{error:?}"
    );
    assert_eq!(packet.charges(), charges);
    let Ok((_destination, _root)) =
        CheckedMachine::import(packet, profile, None, limits)
    else {
        panic!("retry the untouched packet")
    };
    assert_eq!(machine.machine.charged(), fuel);
    let Value::Function(function) = &root.value else {
        panic!("same retained function")
    };
    assert_eq!(Rc::as_ptr(function), address);
    for (old, code) in before
        .iter()
        .zip([first.executable().unwrap(), second.executable().unwrap()])
    {
        let now = stamps(code);
        assert_eq!(old.len(), now.len());
        for ((old_index, old_stamp), (index, stamp)) in old.iter().zip(&now) {
            assert_eq!(old_index, index);
            assert!(Rc::ptr_eq(old_stamp, stamp));
        }
    }
    let Outcome::Done(Ok(later)) = session.line("f 7") else {
        panic!("later ordinary source")
    };
    let code = later.executable().unwrap();
    assert!(matches!(
        machine.run(code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Int(8)))
    ));
    assert!(matches!(
        twin.run(code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Int(8)))
    ));
    assert_eq!(machine.machine.charged(), twin.machine.charged());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "source and destination threads exercise all four independent teardown paths"
)]
fn whole_source_packet_and_staged_owner_drop_on_a_small_stack() {
    for path in 0..4 {
        let packet = std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let declarations = crate::decl::Declarations::new();
                let profile = Rc::new(
                    Profile::<(), ()>::new(
                        CheckedDeclarations::check(
                            &declarations,
                            &[],
                            Limits::default(),
                        )
                        .unwrap(),
                        Vec::new(),
                        ProfileLimits::default(),
                    )
                    .unwrap(),
                );
                let mut session = CheckedSession::new(
                    declarations,
                    crate::check::Options::default(),
                    Limits::default(),
                    ProducerLimits::default(),
                )
                .unwrap();
                let Outcome::Done(Ok(report)) =
                    session.line("f: Integer -> Integer = n => n\nf")
                else {
                    panic!("checked source")
                };
                let mut machine = CheckedMachine::new(profile, None);
                let _ = machine
                    .run(report.executable().unwrap(), RunLimits::default())
                    .unwrap();
                let root = machine.retain_result().unwrap();
                let limits = TransferLimits {
                    depth: 2049,
                    allocations: 1024 * 1024 * 1024,
                    ..TransferLimits::default()
                };
                let mut meter = transfer::new(limits).unwrap();
                let mut run = Owner::new(
                    machine
                        .transfer_export(
                            &root.value,
                            root.origin.as_ref().unwrap(),
                            &mut meter,
                        )
                        .unwrap(),
                );
                // Mechanical teardown stress over a genuine checked source
                // graph. It creates no public caller-to-root conversion.
                let mut value = Value::Unit;
                for _ in 0..2048 {
                    value = Value::seq(alloc::vec![value]);
                }
                core::mem::replace(&mut run.0.as_mut().unwrap().root, value)
                    .release();
                let snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
                super::super::super::TransferPacket {
                    schema: super::super::super::SCHEMA,
                    build: core::any::TypeId::of::<
                        super::super::super::TransferBuild,
                    >(),
                    contents: super::super::super::Contents::Source(snapshot),
                    charges: meter.finish(),
                }
            })
            .unwrap()
            .join()
            .unwrap();
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || {
                if path == 0 {
                    drop(packet);
                    return;
                }
                let profile = Rc::new(
                    Profile::<(), ()>::new(
                        CheckedDeclarations::check(
                            &crate::decl::Declarations::new(),
                            &[],
                            Limits::default(),
                        )
                        .unwrap(),
                        Vec::new(),
                        ProfileLimits::default(),
                    )
                    .unwrap(),
                );
                let limits = TransferLimits {
                    depth: if path == 1 { 2048 } else { 2049 },
                    allocations: 1024 * 1024 * 1024,
                    ..TransferLimits::default()
                };
                let result =
                    CheckedMachine::import(packet, profile, None, limits);
                if path == 1 {
                    let Err(failure) = result else {
                        panic!("deep staged refusal")
                    };
                    let (packet, error) = failure.into_parts();
                    assert!(matches!(
                        error,
                        TransferError::LimitExceeded {
                            bound: crate::admit::TransferBound::Depth,
                            ..
                        }
                    ));
                    drop(packet);
                } else {
                    let (machine, root) = result.unwrap_or_else(|failure| {
                        panic!("deep owner: {:?}", failure.into_parts().1)
                    });
                    if path == 2 {
                        drop(root);
                        drop(machine);
                    } else {
                        drop(machine);
                        drop(root);
                    }
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "inclusive boundary and recoverable retry for all nine independent quotas"
)]
fn callable_import_quotas_accept_exact_and_refuse_one_less() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("io", "pub echo: Integer -> Integer")
        .unwrap();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|member| member.member.name == "echo")
        .unwrap();
    let calls = Rc::new(core::cell::Cell::new(0));
    let observed = Rc::clone(&calls);
    let entry = crate::admit::Entry::new(
        checked_declarations.declaration(selector).unwrap(),
        crate::admit::Transport::Value,
        move |&mut (), call: crate::admit::Invocation<'_>| {
            observed.set(observed.get() + 1);
            crate::embed::Reply::Value(Ok(call.arguments()[0].clone()))
        },
    );
    let profile = Rc::new(
        Profile::new(
            checked_declarations,
            alloc::vec![entry],
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) =
        session.line("use io\nf: Integer -> Integer = n => io.echo (n + 1)\nf")
    else {
        panic!("checked source")
    };
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    let _ = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let generous = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let mut sample = machine.export(&root, generous).unwrap();
    let mut meter = transfer::new(generous).unwrap();
    let run =
        Owner::new(sample.contents.source_mut().thaw(&mut meter).unwrap());
    let staged = meter
        .inspect(|meter| {
            CheckedMachine::transfer_import(
                run.get(),
                Rc::clone(&profile),
                None,
                meter,
            )
        })
        .unwrap();
    meter.edges(3).unwrap();
    let used = meter.finish();
    drop(staged);
    assert!(used.run.members > 0, "destination comparisons are charged");
    for index in 0..9 {
        for zero in [false, true] {
            let mut exact = generous;
            match index {
                0 => exact.bytes = used.bytes,
                1 => exact.payload = used.payload,
                2 => exact.allocations = used.allocations,
                3 => exact.depth = used.depth,
                4 => exact.roots = used.roots,
                5 => exact.run.nodes = used.run.nodes,
                6 => exact.run.edges = used.run.edges,
                7 => exact.run.work = used.run.work,
                8 => exact.run.members = used.run.members,
                _ => unreachable!(),
            }
            let mut less = exact;
            match index {
                0 => less.bytes = if zero { 0 } else { exact.bytes - 1 },
                1 => less.payload = if zero { 0 } else { exact.payload - 1 },
                2 => {
                    less.allocations =
                        if zero { 0 } else { exact.allocations - 1 }
                }
                3 => less.depth = if zero { 0 } else { exact.depth - 1 },
                4 => less.roots = if zero { 0 } else { exact.roots - 1 },
                5 => {
                    less.run.nodes = if zero { 0 } else { exact.run.nodes - 1 }
                }
                6 => {
                    less.run.edges = if zero { 0 } else { exact.run.edges - 1 }
                }
                7 => less.run.work = if zero { 0 } else { exact.run.work - 1 },
                8 => {
                    less.run.members =
                        if zero { 0 } else { exact.run.members - 1 }
                }
                _ => unreachable!(),
            }
            let packet = machine.export(&root, generous).unwrap();
            let original = packet.charges();
            let Err(failure) =
                CheckedMachine::import(packet, Rc::clone(&profile), None, less)
            else {
                panic!("one less {index}")
            };
            let (packet, error) = failure.into_parts();
            assert_eq!(packet.charges(), original);
            assert_eq!(calls.get(), 0, "one-less refusal cannot call the host");
            match (index, error) {
                (
                    0,
                    TransferError::LimitExceeded {
                        bound: crate::admit::TransferBound::Bytes,
                        ..
                    },
                )
                | (
                    1,
                    TransferError::LimitExceeded {
                        bound: crate::admit::TransferBound::Payload,
                        ..
                    },
                )
                | (
                    2,
                    TransferError::LimitExceeded {
                        bound: crate::admit::TransferBound::Allocations,
                        ..
                    },
                )
                | (
                    3,
                    TransferError::LimitExceeded {
                        bound: crate::admit::TransferBound::Depth,
                        ..
                    },
                )
                | (
                    4,
                    TransferError::LimitExceeded {
                        bound: crate::admit::TransferBound::Roots,
                        ..
                    },
                )
                | (
                    5,
                    TransferError::Run(crate::admit::RunError::LimitExceeded {
                        bound: crate::admit::RunBound::Nodes,
                        ..
                    }),
                )
                | (
                    6,
                    TransferError::Run(crate::admit::RunError::LimitExceeded {
                        bound: crate::admit::RunBound::Edges,
                        ..
                    }),
                )
                | (
                    7,
                    TransferError::Run(crate::admit::RunError::LimitExceeded {
                        bound: crate::admit::RunBound::Work,
                        ..
                    }),
                )
                | (
                    8,
                    TransferError::Run(crate::admit::RunError::LimitExceeded {
                        bound: crate::admit::RunBound::Members,
                        ..
                    }),
                ) => (),
                (index, error) => {
                    panic!("wrong refusal {index}: {error:?}")
                }
            }
            let (_machine, imported) = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                exact,
            )
            .unwrap_or_else(|failure| {
                panic!("exact {index}: {:?}", failure.into_parts().1)
            });
            assert!(matches!(imported.value, Value::Function(_)));
            assert_eq!(
                calls.get(),
                0,
                "exact import only proves the host call"
            );
        }
    }
}
