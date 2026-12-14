use super::super::*;
use crate::admit::transfer;
use crate::admit::{
    CheckedMachine, CheckedSession, Limits, ProducerLimits, Profile,
    ProfileLimits, RunLimits, TransferLimits,
};
use crate::embed::Outcome;
use crate::infer::catalog::CheckedDeclarations;
use crate::value::Value;

pub(in crate::admit::transfer) fn data_cycle(data: &mut Data, insert: bool) {
    let last = data.nodes.len() - 1;
    let FrozenNode::Values(values) = &mut data.nodes[last] else {
        panic!("container")
    };
    if insert {
        values.push(FrozenValue::Seq(Ref(last, PhantomData)));
    } else {
        assert!(
            matches!(values.pop(), Some(FrozenValue::Seq(index)) if index.0 == last)
        );
    }
}

#[test]
fn malformed_numeric_source_nodes_refuse_before_reconstruction() {
    for mut value in [
        FrozenValue::F32(f32::NAN.to_bits()),
        FrozenValue::F32(f32::INFINITY.to_bits()),
        FrozenValue::F64(f64::NAN.to_bits()),
        FrozenValue::F64(f64::NEG_INFINITY.to_bits()),
    ] {
        let mut meter = transfer::new(TransferLimits::default()).unwrap();
        let mut input = Import {
            meter: &mut meter,
            locals: Vec::new(),
            depth: 0,
            moving: false,
        };
        assert!(matches!(
            Value::thaw(&mut value, &mut input),
            Err(TransferError::InvalidPacket { .. })
        ));
    }
    for (negative, number, valid) in [
        (false, "0", false),
        (true, "9223372036854775808", false),
        (false, "9223372036854775808", true),
        (true, "9223372036854775809", true),
    ] {
        let mut node = FrozenNode::Big(Box::new(FrozenBig {
            negative,
            magnitude: crate::token::Magnitude::parse(number, 10).unwrap(),
        }));
        let mut meter = transfer::new(TransferLimits::default()).unwrap();
        let mut input = Import {
            meter: &mut meter,
            locals: Vec::new(),
            depth: 0,
            moving: false,
        };
        let result = node.thaw(&mut input);
        if valid {
            result.unwrap().release();
        } else {
            assert!(matches!(result, Err(TransferError::InvalidPacket { .. })));
        }
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one creation mutation matrix checks returned ownership and valid boundary counters"
)]
fn malformed_creation_generations_refuse_without_consuming_the_packet() {
    let declarations = crate::decl::Declarations::new();
    let profile = Rc::new(
        Profile::<(), ()>::new(
            CheckedDeclarations::check(&declarations, &[], Limits::default())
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
        session.line("f: Integer -> Integer = n => n + 1\nf")
    else {
        panic!("checked source")
    };
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    let _ = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    for mutation in 0..10 {
        let mut packet =
            machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let snapshot = packet.contents.source_mut();
        let producer = snapshot
            .nodes
            .iter()
            .position(|node| matches!(node, FrozenNode::Producer(_)))
            .unwrap();
        let (next_generation, next_revision) = match &snapshot.nodes[producer] {
            FrozenNode::Producer(owner) => {
                (owner.next_generation, owner.next_revision)
            }
            _ => unreachable!(),
        };
        let FrozenNode::Catalog(catalog) =
            &mut snapshot.nodes[snapshot.root.catalog.0]
        else {
            panic!("catalog")
        };
        let spaces = catalog
            .generations
            .0
            .as_mut()
            .expect("generations")
            .transfer_test_spaces();
        match mutation {
            0 => spaces
                .iter_mut()
                .flatten()
                .for_each(|generation| *generation = u64::MAX),
            1 | 2 => {
                let generation = spaces.iter_mut().flatten().max().unwrap();
                *generation =
                    next_generation + if mutation == 1 { 1000 } else { 0 };
            }
            3 => *spaces.iter_mut().flatten().next().unwrap() = 0,
            4 => {
                let duplicate = *spaces.iter().flatten().next().unwrap();
                let second = spaces
                    .iter_mut()
                    .filter(|space| !space.is_empty())
                    .nth(1)
                    .unwrap();
                second[0] = duplicate;
            }
            5 => spaces
                .iter_mut()
                .find(|space| space.len() > 1)
                .unwrap()
                .swap(0, 1),
            6 => catalog.revision = next_revision,
            7..=9 => {
                let FrozenNode::Producer(owner) = &mut snapshot.nodes[producer]
                else {
                    unreachable!()
                };
                match mutation {
                    7 => owner.next_generation = 0,
                    8 => owner.next_revision = 0,
                    9 => {
                        owner.next_generation = u64::MAX;
                        owner.next_revision = u64::MAX;
                    }
                    _ => unreachable!(),
                }
            }
            _ => unreachable!(),
        }
        let result = CheckedMachine::import(
            packet,
            Rc::clone(&profile),
            None,
            TransferLimits::default(),
        );
        if mutation == 9 {
            let (mut destination, root) = result.unwrap_or_else(|failure| {
                panic!("valid exhausted counters: {:?}", failure.into_parts().1)
            });
            assert!(matches!(
                destination
                    .run_root(&root, Some(Value::Int(1)), RunLimits::default())
                    .unwrap(),
                Outcome::Done(Ok(Value::Int(2)))
            ));
        } else {
            let Err(failure) = result else {
                panic!("accepted malformed creation {mutation}")
            };
            let (packet, error) = failure.into_parts();
            assert!(
                matches!(error, TransferError::InvalidPacket { .. }),
                "{mutation}: {error:?}"
            );
            assert_eq!(packet.charges(), charges);
            // A failed borrow-only decode leaves the malformed structure intact.
            let Err(retry) = CheckedMachine::import(
                packet,
                Rc::clone(&profile),
                None,
                TransferLimits::default(),
            ) else {
                panic!("mutation disappeared")
            };
            assert!(matches!(
                retry.into_parts().1,
                TransferError::InvalidPacket { .. }
            ));
        }
    }
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(2)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(3)))
    ));
}

#[test]
fn forged_reply_and_input_entries_refuse_without_consuming_the_packet() {
    use crate::{
        admit::{Entry, Invocation, Transport},
        embed::Reply,
    };
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("io", "pub small: Integer -> U8")
        .unwrap();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let entry = Entry::new(
        checked_declarations.declaration(0).unwrap(),
        Transport::Value,
        |(): &mut (), call: Invocation<'_>| {
            Reply::Value(Ok(call.arguments()[0].clone()))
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
    // A declaration with a reply entry and a last line with an input
    // entry, so each forgery only changes an index.
    let Outcome::Done(Ok(report)) = session.line(
        "use io\ng: Integer -> U8 = n => io.small n\nf: U8 -> Integer = n => n\nf",
    ) else {
        panic!("checked source")
    };
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    let _ = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    for input in [false, true] {
        let mut packet =
            machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let snapshot = packet.contents.source_mut();
        let at = snapshot.root.program.0;
        let FrozenNode::Program(program) = &snapshot.nodes[at] else {
            panic!("program")
        };
        assert!(program.input.is_some());
        let tables = program.tables.0;
        let FrozenNode::Tables(tables) = &mut snapshot.nodes[tables] else {
            panic!("tables")
        };
        // The first index past the entries names no entry.
        let past = tables.entries.len();
        if input {
            let FrozenNode::Program(program) = &mut snapshot.nodes[at] else {
                unreachable!()
            };
            program.input = Some(past);
        } else {
            let reply = tables
                .declarations
                .iter_mut()
                .find_map(|declaration| declaration.reply.as_mut())
                .expect("a reply entry");
            *reply = past;
        }
        let Err(failure) = CheckedMachine::import(
            packet,
            Rc::clone(&profile),
            None,
            TransferLimits::default(),
        ) else {
            panic!("accepted a forged entry, input {input}")
        };
        let (packet, error) = failure.into_parts();
        assert!(
            matches!(error, TransferError::InvalidPacket { .. }),
            "input {input}: {error:?}"
        );
        assert_eq!(packet.charges(), charges);
    }
}

#[test]
fn forged_body_indices_refuse_without_consuming_the_packet() {
    let declarations = crate::decl::Declarations::new();
    let profile = Rc::new(
        Profile::<(), ()>::new(
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap(),
            Vec::new(),
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    // A module init, a stored global, an impl value member no line
    // stores, a function and a limit test, so each index kind exists.
    let code = crate::admit::Executable::check_source(
        "use state\nstate.f",
        declarations,
        alloc::vec![(
            "state".into(),
            "pub type Pos: Integer where self > 0\npub type P { n: Integer }\nimpl P { zero = P 0 }\npub saved = 2\npub f: Integer -> Pos = n => Pos (n + P.zero.n + saved)".into(),
        )],
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    for kind in [
        "main",
        "init",
        "init module",
        "global",
        "definition",
        "test",
    ] {
        let mut packet =
            machine.export(&root, TransferLimits::default()).unwrap();
        let charges = packet.charges();
        let snapshot = packet.contents.source_mut();
        let at = snapshot.root.program.0;
        let FrozenNode::Program(program) = &snapshot.nodes[at] else {
            panic!("program")
        };
        let FrozenNode::Tables(tables) = &snapshot.nodes[program.tables.0]
        else {
            panic!("tables")
        };
        let modules = tables.modules.len();
        let FrozenNode::Program(program) = &mut snapshot.nodes[at] else {
            unreachable!()
        };
        // The first index past the bodies (or modules) names none.
        let past = program.bodies.len();
        let some = |indexes: &mut Vec<Option<usize>>| {
            indexes
                .iter_mut()
                .flatten()
                .next()
                .map(|index| *index = past)
        };
        let forged = match kind {
            "main" => {
                program.main = past;
                Some(())
            }
            "init" => program.inits.first_mut().map(|init| init.1 = past),
            "init module" => {
                program.inits.first_mut().map(|init| init.0 = modules)
            }
            "global" => some(&mut program.globals),
            "definition" => some(&mut program.definitions),
            _ => some(&mut program.tests),
        };
        assert!(forged.is_some(), "no {kind} index to forge");
        let Err(failure) = CheckedMachine::import(
            packet,
            Rc::clone(&profile),
            None,
            TransferLimits::default(),
        ) else {
            panic!("accepted a forged {kind} index")
        };
        let (packet, error) = failure.into_parts();
        assert!(
            matches!(error, TransferError::InvalidPacket { .. }),
            "{kind}: {error:?}"
        );
        assert_eq!(packet.charges(), charges);
    }
    // The unforged packet still imports and runs.
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let (mut destination, root) = CheckedMachine::import(
        packet,
        profile,
        None,
        TransferLimits::default(),
    )
    .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1));
    assert!(matches!(
        destination
            .run_root(&root, Some(Value::Int(1)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(3)))
    ));
}

#[test]
fn the_program_index_scan_is_charged_per_index() {
    // A module init, a global, a definition and a limit test.
    let code = crate::admit::Executable::check_source(
        "use state\nstate.f",
        crate::decl::Declarations::new(),
        alloc::vec![(
            "state".into(),
            "pub type Pos: Integer where self > 0\npub saved = 2\npub f: Integer -> Pos = n => Pos (n + saved)".into(),
        )],
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let program = &code.0.program;
    let indices = 1
        + program.inits.len()
        + program.globals.len()
        + program.definitions.len()
        + program.tests.len();
    assert!(indices > 4, "{indices}");
    for (work, admitted) in [(indices - 1, false), (indices, true)] {
        let meter = transfer::new(TransferLimits {
            run: RunLimits {
                work: u64::try_from(work).unwrap(),
                ..RunLimits::default()
            },
            ..TransferLimits::default()
        })
        .unwrap();
        assert_eq!(
            check_program_indices(program, &meter).is_ok(),
            admitted,
            "work {work} of {indices}"
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "each mutation and its inverse remain adjacent around the recovery transaction"
)]
fn malformed_source_ordinals_shapes_coverage_and_stamps_return_unchanged() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("io", "pub type resource File").unwrap();
    let profile = Rc::new(
        Profile::<(), ()>::new(
            CheckedDeclarations::check(&declarations, &[], Limits::default())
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
    let mut machine = CheckedMachine::new(Rc::clone(&profile), None);
    for text in ["use io\nkeep: io.File -> io.File = x => x\nf: Integer -> Integer = n => n\nf", "f"] {
        let Outcome::Done(Ok(report)) = session.line(text) else { panic!("genuine source") };
        let _ = machine.run(report.executable().unwrap(), RunLimits::default()).unwrap();
    }
    let root = machine.retain_result().unwrap();
    let crate::value::Value::Function(function) = &root.value else {
        panic!("function")
    };
    let body = function.body;
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let mut packet = machine.export(&root, limits).unwrap();
    let original = packet.charges();
    for case in 0..7 {
        let snapshot = packet.contents.source_mut();
        let program = snapshot.root.program.0;
        let shape = snapshot.root.shapes[body].as_ref().unwrap().0;
        let mut saved = 0;
        match case {
            0 => packet.schema += 1,
            1 => packet.build = core::any::TypeId::of::<()>(),
            2 => snapshot.root.program.0 = snapshot.nodes.len(),
            3 => snapshot.root.program.0 = snapshot.root.code.0,
            4 => snapshot.root.coverage.bodies[body] = false,
            5 => {
                let FrozenNode::Shape(shape) = &mut snapshot.nodes[shape]
                else {
                    panic!("compiler shape")
                };
                saved = shape.source_node;
                shape.source_node = usize::MAX;
            }
            6 => {
                let FrozenNode::Catalog(catalog) =
                    &snapshot.nodes[snapshot.root.catalog.0]
                else {
                    panic!("catalog")
                };
                saved = catalog.tables.0;
                let FrozenNode::Tables(tables) = &mut snapshot.nodes[saved]
                else {
                    panic!("tables")
                };
                assert!(!tables.resource_cache.is_empty());
                tables.resource_cache.push(tables.resource_cache[0]);
            }
            _ => unreachable!(),
        }
        let Err(failure) =
            CheckedMachine::import(packet, Rc::clone(&profile), None, limits)
        else {
            panic!("malformed case {case}")
        };
        let (returned, error) = failure.into_parts();
        packet = returned;
        assert_eq!(packet.charges(), original);
        assert!(
            matches!(
                error,
                TransferError::InvalidPacket { .. }
                    | TransferError::Run(
                        crate::admit::RunError::InvalidReference { .. }
                            | crate::admit::RunError::InvalidInputReference { .. }
                    )
            ),
            "case {case}: {error:?}"
        );
        let snapshot = packet.contents.source_mut();
        match case {
            0 => {
                assert_eq!(packet.schema, super::super::super::SCHEMA + 1);
                packet.schema = super::super::super::SCHEMA;
            }
            1 => {
                assert_eq!(packet.build, core::any::TypeId::of::<()>());
                packet.build = core::any::TypeId::of::<
                    super::super::super::TransferBuild,
                >();
            }
            2 | 3 => {
                assert_ne!(snapshot.root.program.0, program);
                snapshot.root.program.0 = program;
            }
            4 => {
                assert!(!snapshot.root.coverage.bodies[body]);
                snapshot.root.coverage.bodies[body] = true;
            }
            5 => {
                let FrozenNode::Shape(shape) = &mut snapshot.nodes[shape]
                else {
                    panic!("compiler shape")
                };
                assert_eq!(shape.source_node, usize::MAX);
                shape.source_node = saved;
            }
            6 => {
                let FrozenNode::Tables(tables) = &mut snapshot.nodes[saved]
                else {
                    panic!("tables")
                };
                assert_eq!(
                    tables
                        .resource_cache
                        .pop()
                        .map(|(index, stamp)| (index, stamp.0)),
                    tables
                        .resource_cache
                        .first()
                        .map(|(index, stamp)| (*index, stamp.0))
                );
            }
            _ => unreachable!(),
        }
    }
    let (_machine, root) =
        CheckedMachine::import(packet, profile, None, limits).unwrap_or_else(
            |failure| panic!("repaired packet: {:?}", failure.into_parts().1),
        );
    assert!(matches!(root.value, Value::Function(_)));
}
