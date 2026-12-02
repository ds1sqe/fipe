use super::*;
use crate::mir::{Block, Operand, Rvalue, Statement, Terminator};

fn joining_program() -> crate::mir::Program {
    let ast = crate::parse::parse(crate::lex::lex("1")).unwrap();
    let unit = crate::check::check(
        &ast,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let mut program = crate::check::program(&unit);
    let body = &mut program.bodies[program.main];
    body.locals =
        alloc::vec![crate::mir::Local { ty: hir::Type::Unit, slot: None }; 2];
    let block = |key: Option<usize>, terminator| Block {
        statements: key.map_or_else(Vec::new, |constructor| {
            alloc::vec![Statement::Assign(
                0,
                Rvalue::Construct {
                    meaning: 0,
                    constructor,
                    fields: Vec::new()
                }
            )]
        }),
        terminator,
        nodes: Vec::new(),
    };
    body.blocks = alloc::vec![
        block(
            None,
            Terminator::Switch {
                value: Operand::Local(1),
                cases: alloc::vec![(0, 1)],
                otherwise: Some(2)
            }
        ),
        block(Some(0), Terminator::Goto(3)),
        block(Some(1), Terminator::Goto(3)),
        block(
            None,
            Terminator::Switch {
                value: Operand::Local(0),
                cases: alloc::vec![(0, 4)],
                otherwise: Some(5)
            }
        ),
        block(None, Terminator::Return),
        block(None, Terminator::Return),
    ];
    program
}

#[test]
fn discovered_predecessors_follow_reference_order_once_per_block() {
    let mut program = joining_program();
    let body = program.main;
    let blocks = &mut program.bodies[body].blocks;
    blocks[2].terminator = Terminator::Switch {
        value: Operand::Local(0),
        cases: alloc::vec![(0, 3), (1, 3)],
        otherwise: Some(3),
    };
    blocks.resize(40, blocks[4].clone());
    let mut references: Vec<_> = (4..40).map(|block| (body, block)).collect();
    references.push((body, 2));
    let meter = RunMeter::new(super::super::RunLimits::default());
    let mut index = OnceCell::new();
    let incoming = |index: &OnceCell<Predecessors>,
                    sites: &[(usize, usize)]| {
        Predecessors::get(Some(index), &program, sites, body, 3, &meter)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(incoming(&index, &references), [2]);
    Predecessors::extend(
        Some(&mut index),
        &program,
        &mut references,
        alloc::vec![(body, 1), (body, 2)],
        &meter,
    )
    .unwrap();
    assert_eq!(incoming(&index, &references), [2, 1]);
}

#[test]
fn an_indexed_predecessor_lookup_charges_each_step() {
    let mut program = joining_program();
    let body = program.main;
    let blocks = &mut program.bodies[body].blocks;
    blocks.resize(40, blocks[4].clone());
    // More than 32 sites, so the first lookup builds the index.
    let references: Vec<_> = (0..40).map(|block| (body, block)).collect();
    let meter = RunMeter::new(super::super::RunLimits::default());
    let index = OnceCell::new();
    let lookup = || {
        let before = meter.charges();
        let incoming = Predecessors::get(
            Some(&index),
            &program,
            &references,
            body,
            3,
            &meter,
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
        assert_eq!(incoming, [1, 2]);
        let after = meter.charges();
        (
            after.nodes - before.nodes,
            after.edges - before.edges,
            after.work - before.work,
        )
    };
    // The build pays the table, the body slots and six target slots,
    // one unit per site and per out-edge, and the six stored edges.
    let slots = 1 + (body + 1) + 6;
    let built = u64::try_from(slots + 40 + 6 + 6).unwrap();
    // Each lookup then pays one unit plus one per predecessor.
    assert_eq!(lookup(), (slots, 6, built + 3));
    assert_eq!(lookup(), (0, 0, 3));
}

#[test]
fn a_join_reads_both_projections_of_the_same_operand() {
    let mut program = joining_program();
    let first = program.constants.len();
    program.constants.extend([Value::Int(7), Value::Int(11)]);
    let body = &mut program.bodies[program.main];
    body.locals.push(body.locals[0].clone());
    body.blocks.truncate(4);
    body.blocks[3].terminator = Terminator::Return;
    body.blocks[0].statements.push(Statement::Assign(
        2,
        Rvalue::Tuple(alloc::vec![
            Operand::Const(first),
            Operand::Const(first + 1)
        ]),
    ));
    for field in 0..2 {
        body.blocks[1 + field].statements[0] =
            Statement::Assign(0, Rvalue::Field(Operand::Local(2), field));
    }
    let references: Vec<_> = (0..4).map(|b| (program.main, b)).collect();
    let values = borrowed_values(
        &program,
        program.main,
        OperandUse {
            default: None,
            context: 0,
            block: 3,
            before: 0,
            operand: Operand::Local(0),
            fields: Vec::new(),
        },
        None,
        &references,
        &Rc::new(RunMeter::new(super::super::RunLimits::default())),
    )
    .unwrap();
    assert_eq!(values.len(), 2);
    assert!(values.contains(&&Value::Int(7)));
    assert!(values.contains(&&Value::Int(11)));
}

#[test]
fn later_predecessors_add_edges_before_feasibility_is_published() {
    let program = joining_program();
    let meter = Rc::new(RunMeter::new(super::super::RunLimits::default()));
    let feasible =
        Feasible::build(&program, &[], &[], program.main, None, &meter)
            .unwrap();
    assert!(feasible.edge(3, 4, &meter).unwrap());
    assert!(feasible.edge(3, 5, &meter).unwrap());
}

mod conservative_flow {
    use super::*;

    fn global_flow() -> (crate::mir::Program, usize) {
        let mut program = joining_program();
        let global = program.globals.len();
        program.globals.push(None);
        let block = |statements, terminator| Block {
            statements,
            terminator,
            nodes: Vec::new(),
        };
        program.bodies[program.main].blocks = alloc::vec![
            block(
                alloc::vec![
                    Statement::Assign(
                        0,
                        Rvalue::Construct {
                            meaning: 0,
                            constructor: 1,
                            fields: Vec::new()
                        }
                    ),
                    Statement::Store {
                        definition: global,
                        value: Operand::Local(0)
                    },
                ],
                Terminator::Goto(1)
            ),
            block(
                Vec::new(),
                Terminator::Switch {
                    value: Operand::Global(global),
                    cases: alloc::vec![(0, 2)],
                    otherwise: Some(3)
                }
            ),
            block(Vec::new(), Terminator::Return),
            block(Vec::new(), Terminator::Return),
        ];
        (program, global)
    }

    fn both_edges(program: &crate::mir::Program, from: usize, label: &str) {
        let meter =
            Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
        let feasible =
            Feasible::build(program, &[], &[], program.main, None, &meter)
                .unwrap();
        assert!(
            feasible.edge(from, 2, &meter).unwrap(),
            "{label}: success edge"
        );
        assert!(
            feasible.edge(from, 3, &meter).unwrap(),
            "{label}: miss edge"
        );
    }

    #[test]
    fn guards_entries_and_inline_natives_forget_global_constructor_facts() {
        for statement in [
            Statement::Enter {
                entry: 0,
                value: Operand::Local(1),
            },
            Statement::Assign(
                1,
                Rvalue::Native {
                    op: 0,
                    args: Vec::new(),
                },
            ),
        ] {
            let (mut program, _) = global_flow();
            program.bodies[program.main].blocks[0]
                .statements
                .push(statement);
            both_edges(&program, 1, "statement may enter code");
        }
        let (mut program, _) = global_flow();
        program.bodies[program.main].blocks[0].terminator = Terminator::Test {
            predicate: hir::Predicate::Nonzero { when_integer: true },
            value: Operand::Local(1),
            pass: 1,
            fail: 1,
        };
        both_edges(&program, 1, "guard may enter code");
    }

    #[test]
    fn initializer_reads_forget_facts_in_statements_and_terminators() {
        for terminator in [false, true] {
            let (mut program, _) = global_flow();
            let lazy = program.globals.len();
            program.globals.push(Some(program.main));
            let block = &mut program.bodies[program.main].blocks[0];
            if terminator {
                block.terminator = Terminator::Switch {
                    value: Operand::Global(lazy),
                    cases: alloc::vec![(0, 1)],
                    otherwise: Some(1),
                };
            } else {
                block.statements.push(Statement::Assign(
                    1,
                    Rvalue::Use(Operand::Global(lazy)),
                ));
            }
            both_edges(&program, 1, "lazy initializer may write globals");
        }
    }

    #[test]
    fn a_call_destination_cannot_keep_its_old_constructor() {
        let (mut program, _) = global_flow();
        let body = &mut program.bodies[program.main];
        body.blocks[0].terminator = Terminator::Call {
            callee: crate::mir::Callee::Host(0),
            args: Vec::new(),
            meanings: Vec::new(),
            dest: 0,
            target: 1,
        };
        let Terminator::Switch { value, .. } = &mut body.blocks[1].terminator
        else {
            unreachable!()
        };
        *value = Operand::Local(0);
        both_edges(&program, 1, "call result is unknown");
    }

    #[test]
    fn recorded_entry_facts_never_seed_another_body() {
        let (mut program, global) = global_flow();
        program.bodies[program.main].blocks[0].statements.clear();
        let index = program.bodies.len();
        program.bodies.push(program.bodies[program.main].clone());
        let facts = EntryFacts(alloc::vec![(global, 1)]);
        let meter =
            Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
        let feasible =
            Feasible::build(&program, &[], &[], index, Some(&facts), &meter)
                .unwrap();
        assert!(feasible.edge(1, 2, &meter).unwrap());
        assert!(feasible.edge(1, 3, &meter).unwrap());
    }

    #[test]
    fn callback_and_member_natives_forget_known_global_tags() {
        for (text, name) in [
            ("[1, 2] | map (n => n + 1)", "map"),
            ("[1, 2] | sum", "sum"),
        ] {
            let ast = crate::parse::parse(crate::lex::lex(text)).unwrap();
            let unit = crate::check::check(
                &ast,
                &crate::decl::Declarations::new(),
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let mut compiled = crate::compile::admission::compile(
                &unit,
                Rc::new(RunMeter::new(crate::admission::RunLimits::default())),
                crate::capture::requirements,
            )
            .unwrap();
            let shapes: Vec<_> = compiled
                .shapes
                .iter()
                .map(|shape| Some(Rc::clone(shape)))
                .collect();
            let program = &mut compiled.program;
            let site = program.bodies[program.main].blocks.iter().position(|block| {
            matches!(block.terminator, Terminator::Call { callee: crate::mir::Callee::Native(index), .. } if program.tables.borrow().declarations[index].label == name)
        }).expect("native call");
            let global = program.globals.len();
            program.globals.push(None);
            let constant = program.constants.len();
            program.constants.push(Value::Int(1));
            let body = &mut program.bodies[program.main];
            let next = body.blocks.len();
            let block = &mut body.blocks[site];
            block.statements.push(Statement::Store {
                definition: global,
                value: Operand::Const(constant),
            });
            let node = *block.nodes.last().unwrap();
            block.nodes.insert(block.nodes.len() - 1, node);
            let Terminator::Call { target, .. } = &mut block.terminator else {
                unreachable!()
            };
            *target = next;
            body.blocks.extend([
                Block {
                    statements: Vec::new(),
                    terminator: Terminator::Switch {
                        value: Operand::Global(global),
                        cases: alloc::vec![(0, next + 1)],
                        otherwise: Some(next + 2),
                    },
                    nodes: Vec::new(),
                },
                Block {
                    statements: Vec::new(),
                    terminator: Terminator::Return,
                    nodes: Vec::new(),
                },
                Block {
                    statements: Vec::new(),
                    terminator: Terminator::Return,
                    nodes: Vec::new(),
                },
            ]);
            let meter =
                Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
            let feasible = Feasible::build(
                program,
                &shapes,
                &[],
                program.main,
                None,
                &meter,
            )
            .unwrap();
            assert!(feasible.edge(next, next + 1, &meter).unwrap(), "{name}");
            assert!(feasible.edge(next, next + 2, &meter).unwrap(), "{name}");
        }
    }

    #[test]
    fn called_contexts_cannot_borrow_the_runs_main_entry_facts() {
        let (mut program, global) = global_flow();
        program.bodies[program.main].blocks[0].statements.clear();
        let meter =
            Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
        let machine = crate::vm::Machine::new(None);
        for origin in [None, Some(ValueSource::Data)] {
            let mut trace = InputRoots {
                callables: Vec::new(),
            }
            .calls(&program, &[], &[], &machine, &meter)
            .unwrap();
            trace.facts = Some(Rc::new(EntryFacts(alloc::vec![(global, 1)])));
            let arguments = if origin.is_none() {
                alloc::vec![Some(ArgumentSource::Sources(alloc::vec![
                    ValueSource::Data
                ]))]
            } else {
                Vec::new()
            };
            let context = trace
                .insert(
                    program.main,
                    Rc::new(Forest::default()),
                    origin,
                    arguments,
                    &meter,
                )
                .unwrap();
            assert!(trace.contexts[context]
                .feasible
                .edge(1, 2, &meter)
                .unwrap());
            assert!(trace.contexts[context]
                .feasible
                .edge(1, 3, &meter)
                .unwrap());
        }
    }

    #[test]
    fn entry_facts_require_idle_slots_and_no_pending_initializer() {
        use crate::admission::{
            CheckedSession, Limits, ProducerLimits, RunLimits,
        };
        for pending in [false, true] {
            let mut source = CheckedSession::new(
                crate::decl::Declarations::new(),
                crate::check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let publish = |source: &mut CheckedSession, text| {
                let crate::embed::Outcome::Done(report) = source.line(text)
                else {
                    panic!("no files")
                };
                report.unwrap().into_executable().unwrap()
            };
            let first =
                publish(&mut source, "r: Result<Integer, String> = Err \"e\"");
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let mut machine = crate::vm::Machine::new(None);
            let prepared = crate::admission::machine::prepare_program(
                &machine,
                &first,
                &[],
                None,
                true,
                &meter,
            )
            .unwrap();
            let (_, owners, first) =
                prepared.finish(&[], &meter).unwrap().install(&mut machine);
            assert!(matches!(
                crate::admission::machine::run_installed(&mut machine),
                crate::embed::Outcome::Done(Ok(_))
            ));
            let mut next = publish(&mut source, "Ok x = r\n\"s\"");
            if pending {
                // Force a pending original-body initializer to isolate the
                // entry check from how the compiler orders module imports.
                let program = &mut Rc::get_mut(&mut next.0).unwrap().program;
                program.inits.push((0, program.main));
            }
            let prepared = crate::admission::machine::prepare_program(
                &machine,
                &next,
                &owners,
                Some(&first.0.catalog),
                false,
                &meter,
            )
            .unwrap();
            assert_eq!(
                EntryFacts::collect(&prepared, &machine, &meter)
                    .unwrap()
                    .0
                    .is_empty(),
                pending
            );
            let (_, owners, next) =
                prepared.finish(&[], &meter).unwrap().install(&mut machine);
            let paused = crate::admission::machine::prepare_program(
                &machine,
                &next,
                &owners,
                Some(&next.0.catalog),
                false,
                &meter,
            )
            .unwrap();
            assert!(EntryFacts::collect(&paused, &machine, &meter)
                .unwrap()
                .0
                .is_empty());
            assert!(machine.abandon());
        }
    }

    #[test]
    fn source_edges_and_return_blocks_each_exclude_impossible_callables() {
        for joined in [false, true] {
            let mut program = joining_program();
            let main = program.main;
            let body = &mut program.bodies[main];
            body.blocks[0].statements.push(Statement::Assign(
                1,
                Rvalue::Construct {
                    meaning: 0,
                    constructor: 1,
                    fields: Vec::new(),
                },
            ));
            body.blocks[1].statements = alloc::vec![Statement::Assign(
                0,
                Rvalue::Closure {
                    body: main,
                    captures: Vec::new(),
                    meanings: Vec::new()
                },
            )];
            let end = if joined {
                Terminator::Goto(3)
            } else {
                Terminator::Return
            };
            body.blocks[1].terminator = end.clone();
            body.blocks[2].terminator = end;
            if joined {
                body.blocks[3].terminator = Terminator::Return;
            }
            body.blocks.truncate(if joined { 4 } else { 3 });
            let references: Vec<_> = (0..program.bodies[main].blocks.len())
                .map(|block| (main, block))
                .collect();
            let meter =
                Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
            let machine = crate::vm::Machine::new(None);
            let mut trace = InputRoots {
                callables: Vec::new(),
            }
            .calls(&program, &[], &[], &machine, &meter)
            .unwrap();
            let context = trace
                .insert(
                    main,
                    Rc::new(Forest::default()),
                    None,
                    Vec::new(),
                    &meter,
                )
                .unwrap();
            let (sources, complete) = if joined {
                trace
                    .sources(
                        &program,
                        &references,
                        OperandUse {
                            default: None,
                            context,
                            block: 3,
                            before: 0,
                            operand: Operand::Local(0),
                            fields: Vec::new(),
                        },
                        &meter,
                    )
                    .unwrap()
            } else {
                trace
                    .return_fields(&program, &references, context, &[], &meter)
                    .unwrap()
            };
            assert!(complete);
            assert!(
                matches!(
                    sources.as_slice(),
                    [ValueSource::Aggregate { block: 2, .. }]
                ),
                "joined={joined}"
            );
        }
    }
}

#[test]
fn constructor_flow_charges_each_limit_at_its_exact_boundary() {
    let program = joining_program();
    let run = |limits| {
        let meter = Rc::new(RunMeter::new(limits));
        let result =
            Feasible::build(&program, &[], &[], program.main, None, &meter);
        (result, meter.charges())
    };
    let limits = super::super::RunLimits::default();
    let (result, charges) = run(limits);
    assert!(result.is_ok());
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let mut exact = limits;
        match bound {
            RunBound::Nodes => exact.nodes = charges.nodes,
            RunBound::Edges => exact.edges = charges.edges,
            RunBound::Work => exact.work = charges.work,
            RunBound::Members => unreachable!(),
        }
        assert!(run(exact).0.is_ok());
        match bound {
            RunBound::Nodes => exact.nodes -= 1,
            RunBound::Edges => exact.edges -= 1,
            RunBound::Work => exact.work -= 1,
            RunBound::Members => unreachable!(),
        }
        assert!(
            matches!(run(exact).0, Err(RunError::LimitExceeded { bound: actual, .. }) if actual == bound)
        );
    }
}
