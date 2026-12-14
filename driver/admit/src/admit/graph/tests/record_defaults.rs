use super::super::*;
use super::support::*;
use crate::hir::Derived;
use crate::value::typework;
use crate::{
    admit::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};
use alloc::boxed::Box;

#[test]
fn retained_expanded_record_default_keeps_its_literal_child_source() {
    let (code, machine, values, _) = stored_checked_callback_fixture(
        "type Holder: Default { value: Vec<Integer> }\nwrapper: () -> Holder = _ => Holder.default\n(wrapper, ())",
        crate::decl::Declarations::new(),
    );
    let Value::Function(function) = &values[0] else {
        panic!("actual retained wrapper");
    };
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let owners = alloc::vec![Rc::clone(&code.0.catalog); machine.program().unwrap().bodies.len()];
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &owners,
        Some(&code.0.catalog),
        false,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let holder = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Holder")
        .unwrap();
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Meaning {
            index: holder,
            arguments: Vec::new(),
        }),
    };
    let mut roots =
        InputRoots::collect(&values[0], &expected, &tables, &prelude, &meter)
            .unwrap();
    drop(tables);
    roots
        .closure_parts(program, prepared.shapes(), &prelude, &meter)
        .unwrap();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[function.body],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let fuel = machine.charged();
    let mut trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    let (index, call) = trace
        .calls
        .iter()
        .enumerate()
        .find(|(_, call)| {
            matches!(
                program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Derived {
                        kind: Derived::Default,
                        ..
                    },
                    ..
                }
            )
        })
        .expect("the retained wrapper reaches its actual derived default");
    assert!(call.complete);
    assert!(call.targets.is_empty());
    let context = call.context;
    let root = call
        .results
        .iter()
        .find_map(|result| {
            if let CallResult::DefaultPart(part) = result {
                Some(*part)
            } else {
                None
            }
        })
        .expect("the record default has a source part");
    assert!(matches!(trace.defaults[root].kind,
        crate::admit::machine::DefaultPartKind::Record { meaning, constructor: 0 } if meaning == holder));
    let child = *trace.defaults[root]
        .children
        .iter()
        .find(|child| {
            matches!(
                trace.defaults[**child].kind,
                crate::admit::machine::DefaultPartKind::Leaf(
                    crate::value::structural::DefaultLeaf::Sequence
                )
            )
        })
        .expect("the original record default retains its Sequence child");
    assert_eq!(trace.defaults[child].parent, Some(root));
    assert_eq!(trace.defaults[child].call, index);
    assert!(
        trace.defaults[child].complete && trace.defaults[child].source_complete
    );
    let (sources, ready) = trace
        .return_fields(program, &references, context, &[0], &meter)
        .unwrap();
    assert!(ready);
    assert!(sources.iter().any(|source| matches!(source, ValueSource::DefaultPart(part) if *part == child)));
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn actual_composite_default_written_siblings_share_the_stored_initializer_value(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let code = Executable::check_source(
        "use host\ntype Token: Default { callback: () -> Integer }\nimpl Token: Default { default = { seed = 7\nSelf { callback: (_ => host.echo seed) } } }\ntype Holder: Default { left: Token, right: Token }\nvalue: Holder = Holder\nfresh = value.default\n(fresh, (fresh.left.callback (), fresh.right.callback ()))",
        declarations, Vec::new(), crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
    let mut control = Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    for _ in 0..2 {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            environment,
        }) = outcome
        else {
            panic!("ordinary written sibling callback: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            "echo"
        );
        assert_eq!(arguments, [Value::Int(7)]);
        assert!(environment.is_empty());
        outcome = control.reply(
            &code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(7))),
        );
    }
    let Outcome::Done(Ok(Value::Tuple(returned))) = outcome else {
        panic!("both original callbacks complete");
    };
    assert!(
        matches!(&returned[1], Value::Tuple(values) if values.as_slice() == [Value::Int(7), Value::Int(7)])
    );
    let Value::Record(holder) = &returned[0] else {
        panic!("actual Holder result");
    };
    let callback = |field: usize| {
        let Value::Record(token) = &holder.fields[field] else {
            panic!("actual written Token");
        };
        let Value::Function(callback) = &token.fields[0] else {
            panic!("actual written callback");
        };
        callback
    };
    let left = callback(0);
    let right = callback(1);
    assert_eq!(left.body, right.body);
    assert_eq!(left.captures.as_slice(), [Value::Int(7)]);
    assert_eq!(right.captures.as_slice(), [Value::Int(7)]);
    // `value: Holder = Holder` reads the unset `Token.default` global first: the VM
    // runs its initializer once and stores it, then the Derived walk's written rows
    // return that stored value. Both siblings therefore hold one closure.
    assert!(
        Rc::ptr_eq(left, right),
        "same-typed written siblings share the stored initializer value"
    );
    let fuel = control.charged();
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let written = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "default")
        .unwrap();
    assert!(
        program.definitions[written].is_none(),
        "written Token.default is a value member"
    );
    let initializer = program.globals[written]
        .expect("unset value member has an initializer body");
    let root = trace
        .defaults
        .iter()
        .enumerate()
        .find_map(|(index, part)| {
            (part.parent.is_none()
                && matches!(&part.schema.0[0], hir::Type::Meaning {index, ..}
            if program.tables.borrow().meanings[*index].label == "Holder"))
            .then_some(index)
        })
        .unwrap();
    assert!(
        trace.defaults[root].complete && trace.defaults[root].source_complete
    );
    let call = trace.defaults[root].call;
    let site = trace.calls[call].site;
    assert!(matches!(
        &program.bodies[site.0].blocks[site.1].terminator,
        crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Derived {
                kind: Derived::Default,
                ..
            },
            ..
        }
    ));
    let first_read = program.bodies[site.0].blocks[site.1].statements.iter().position(|statement| matches!(statement,
        crate::mir::Statement::Assign(_, crate::mir::Rvalue::Use(crate::mir::Operand::Global(definition))) if *definition == written));
    assert!(
        first_read.is_some(),
        "the record expansion reads the global before the Derived call"
    );
    let main = trace.calls[call].context;
    assert_eq!(trace.contexts[main].body, program.main);
    let children = trace.defaults[root].children.clone();
    assert_eq!(children.len(), 2);
    assert!(typework::types_equal(
        &trace.defaults[children[0]].schema.0[0],
        &trace.defaults[children[1]].schema.0[0],
        &meter
    )
    .unwrap());
    for &child in &children {
        assert_eq!(trace.defaults[child].parent, Some(root));
        assert_eq!(trace.defaults[child].call, call);
        assert_eq!(trace.defaults[child].global, Some(written));
        assert!(
            !trace.defaults[child].initializer_used,
            "an initialized slot answers each occurrence"
        );
    }
    let entered: Vec<usize> = trace
        .contexts
        .iter()
        .enumerate()
        .filter(|(_, context)| {
            context.body == initializer && context.entered_by.is_some()
        })
        .map(|(index, _)| index)
        .collect();
    assert_eq!(entered.len(), 1, "the actual initializer runs exactly once");
    let creator = entered[0];
    assert_eq!(
        trace.contexts[creator].entered_by,
        Some(EnteredBy::Global(main))
    );
    assert!(trace.calls[call].targets.iter().all(|&target| trace.contexts[target].body != initializer),
        "the Derived walk returns the stored value without entering the initializer");
    for field in [0, 1] {
        let projected = trace
            .source_work(
                program,
                &references,
                SourceWork::Emit {
                    source: ValueSource::DefaultPart(root),
                    fields: alloc::vec![0, field],
                    goal: 0,
                },
                &meter,
            )
            .unwrap();
        assert!(projected.complete && !projected.values.is_empty());
        for source in projected.values {
            let view = trace
                .view_state(source, program, prepared.shapes(), &meter)
                .unwrap()
                .unwrap();
            let ValueSource::Closure {
                context,
                block,
                statement,
            } = view.source
            else {
                panic!("actual written callback creator");
            };
            assert_eq!(
                context, creator,
                "each field resolves to the single actual initializer run"
            );
            assert_eq!(trace.view_body(&view, program).unwrap(), left.body);
            let crate::mir::Statement::Assign(
                _,
                crate::mir::Rvalue::Closure { captures, .. },
            ) = &program.bodies[initializer].blocks[block].statements
                [statement]
            else {
                unreachable!()
            };
            assert_eq!(captures.len(), 1);
            let (captured, ready) = trace
                .sources(
                    program,
                    &references,
                    OperandUse {
                        default: None,
                        context,
                        block,
                        before: statement,
                        operand: captures[0],
                        fields: Vec::new(),
                    },
                    &meter,
                )
                .unwrap();
            assert!(ready && !captured.is_empty());
            assert!(captured.iter().all(|source| matches!(
                source,
                ValueSource::Value(Value::Int(7))
            )));
        }
    }
    assert_eq!(control.charged(), fuel);
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn written_default_global_read_on_one_switch_arm_stays_conservative() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer\npub flag: () -> Bool")
        .unwrap();
    let code = Executable::check_source(
        "use host\ntype Token: Default { callback: () -> Integer }\nimpl Token: Default { default = { seed = 7\nSelf { callback: (_ => host.echo seed) } } }\ntype Holder: Default { left: Token, right: Token }\nflag = host.flag ()\nother = Token { callback: (_ => 1) }\nvalue: Holder = if flag { Holder } else { Holder { left: other, right: other } }\nfresh = value.default\n(fresh, (fresh.left.callback (), fresh.right.callback ()))",
        declarations, Vec::new(), crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let written = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "default")
        .unwrap();
    let reads = |block: &crate::mir::Block| {
        block.statements.iter().any(|statement| matches!(statement,
        crate::mir::Statement::Assign(_, crate::mir::Rvalue::Use(crate::mir::Operand::Global(definition))) if *definition == written))
    };
    let root = trace.defaults.iter().position(|part| part.parent.is_none() && matches!(&part.schema.0[0],
        hir::Type::Meaning {index, ..} if program.tables.borrow().meanings[*index].label == "Holder")).unwrap();
    let site = trace.calls[trace.defaults[root].call].site;
    let blocks = &program.bodies[site.0].blocks;
    assert!(
        !reads(&blocks[site.1]),
        "the Derived site block itself does not read the global"
    );
    // Exactly one Goto arm into the Derived site reads the global; the other
    // reaches it from a Switch that does not, so the slot may still be unset.
    let arms: Vec<bool> = blocks
        .iter()
        .filter(|block| {
            matches!(block.terminator,
        crate::mir::Terminator::Goto(target) if target == site.1)
        })
        .map(reads)
        .collect();
    assert_eq!(arms.len(), 2);
    assert_eq!(arms.iter().filter(|read| **read).count(), 1);
    assert!(blocks.iter().any(|block| matches!(
        block.terminator,
        crate::mir::Terminator::Switch { .. }
    )));
    for &child in &trace.defaults[root].children {
        assert_eq!(trace.defaults[child].global, Some(written));
        assert!(
            trace.defaults[child].initializer_used,
            "the unread arm still enters the unset initializer"
        );
        assert!(
            !trace.defaults[child].source_complete,
            "a read on one arm does not dominate the Derived site"
        );
    }
    assert!(!trace.defaults[root].source_complete);
}

#[test]
fn actual_composite_default_children_keep_native_consumers_and_proof_bounds() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub echo: Integer -> Integer\npub keep: Integer -> Bool",
        )
        .unwrap();
    let code = Executable::check_source(
        "use host\ntype Holder: Default { xs: Vec<Integer>, none: Maybe<Integer> }\nmapper: Integer -> String = n => { _ = host.echo n\n\"unused\" }\npredicate: Integer -> Bool = n => host.keep n\ncontinuation: Integer -> Maybe<Bool> = n => { _ = host.echo n\nNothing }\nvalue: Holder = Holder\nfresh = value.default\nmapped = fresh.xs | map mapper\nfiltered = fresh.xs | filter predicate\nchained = Maybe.then continuation fresh.none\n(mapped, filtered, chained)",
        declarations, Vec::new(), crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
    let definition = |label: &str| {
        code.0
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == label)
            .unwrap()
    };
    let mut control = Machine::new(None);
    let outcome = control.run(&code.0.program);
    let Outcome::Done(Ok(Value::Tuple(returned))) = outcome else {
        panic!("original empty/inactive children never enter their Host-bearing callbacks: {outcome:?}");
    };
    assert!(
        matches!(returned.as_slice(), [Value::Seq(a), Value::Seq(b), Value::Record(c)]
        if a.is_empty() && b.is_empty() && c.constructor == 1 && c.fields.is_empty())
    );
    let Value::Record(fresh) = control
        .globals()
        .find(|(index, _)| *index == definition("fresh"))
        .unwrap()
        .1
    else {
        panic!("actual root result");
    };
    assert!(
        matches!((&fresh.fields[1], &returned[2]), (Value::Record(a), Value::Record(b)) if Rc::ptr_eq(a, b))
    );
    let original_fuel = control.charged();
    let machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let measured = Rc::new(RunMeter::new(RunLimits::default()));
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &measured)
    .unwrap();
    let used = measured.charges();
    let root = trace.calls.iter().enumerate().find_map(|(index, call)| {
        matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Derived {kind: Derived::Default,
                ty: hir::Type::Meaning {index, ..}}, ..} if program.tables.borrow().meanings[*index].label == "Holder")
            .then_some(index)
    }).expect("actual main contains the source value-member Derived root");
    assert!(trace.calls[root].complete);
    assert!(trace.contexts[trace.calls[root].context]
        .entered_by
        .is_some());
    for label in ["mapper", "predicate", "continuation"] {
        let body = program.definitions[definition(label)].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == body));
        assert!(trace
            .contexts
            .iter()
            .filter(|context| context.body == body)
            .all(|context| context.entered_by.is_none()));
    }
    for label in ["map", "filter", "then"] {
        let call = trace.calls.iter().find(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..}
                if program.tables.borrow().declarations[declaration].label == label)).unwrap();
        assert!(
            call.complete && call.targets.is_empty(),
            "known root child drives {label} without callback entry"
        );
        assert!(!call.results.is_empty());
    }
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    for field in 0..3 {
        let (sources, ready) = trace
            .return_fields(program, &references, main, &[field], &setup)
            .unwrap();
        assert!(ready && !sources.is_empty());
        for source in sources {
            assert!(trace
                .preflight_source(source, program, &references, &setup)
                .unwrap());
            let leaf = match source {
                ValueSource::MappedOutput(index) => {
                    trace.mapped_outputs[index].source
                }
                ValueSource::NativeOutput(index) => trace.outputs[index].source,
                _ => panic!("actual selected native result owner"),
            };
            let ValueSource::DefaultLeaf(leaf) = leaf else {
                panic!("original child producer");
            };
            assert_eq!(leaf.call, root);
            let part = leaf.part.expect("child schema belongs to its occurrence, not the whole Holder result");
            assert!(trace.defaults[part].parent.is_some());
        }
    }
    trace.calls[root].complete = false;
    let (known, ready) = trace
        .return_fields(program, &references, main, &[0], &setup)
        .unwrap();
    assert!(
        !known.is_empty() && !ready,
        "known child sources survive a pending producing root"
    );
    for source in known {
        assert!(!trace
            .preflight_source(source, program, &references, &setup)
            .unwrap());
    }
    trace.calls[root].complete = true;
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    let proof = Rc::new(RunMeter::new(exact));
    let exact_trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &proof)
    .unwrap();
    assert_eq!(proof.charges(), used);
    assert_eq!(exact_trace.calls.len(), trace.calls.len());
    drop(exact_trace);
    for (limits, bound) in [
        (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
        (
            RunLimits {
                nodes: exact.nodes - 1,
                ..exact
            },
            RunBound::Nodes,
        ),
        (RunLimits { edges: 0, ..exact }, RunBound::Edges),
        (
            RunLimits {
                edges: exact.edges - 1,
                ..exact
            },
            RunBound::Edges,
        ),
        (
            RunLimits {
                members: 0,
                ..exact
            },
            RunBound::Members,
        ),
        (
            RunLimits {
                members: exact.members - 1,
                ..exact
            },
            RunBound::Members,
        ),
        (RunLimits { work: 0, ..exact }, RunBound::Work),
        (
            RunLimits {
                work: exact.work - 1,
                ..exact
            },
            RunBound::Work,
        ),
    ] {
        assert!(
            matches!(InputRoots {callables: Vec::new()}.calls_prepared(&prepared, &references, &machine,
            &Rc::new(RunMeter::new(limits))), Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
        );
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
        assert_eq!(control.charged(), original_fuel);
    }
}

#[test]
fn native_empty_default_retains_ready_whole_mapped_output_and_producer() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let code = Executable::check_source(
        "use host\nmapper: Integer -> Integer = value => host.echo value\ninput: Vec<Integer> = Vec.default\ninput | map mapper",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let producer = trace
        .calls
        .iter()
        .enumerate()
        .find_map(|(index, call)| {
            let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Native(declaration),
                ..
            } = program.bodies[call.site.0].blocks[call.site.1].terminator
            else {
                return None;
            };
            crate::admit::machine::native_default(program, declaration, &meter)
                .unwrap()
                .then_some(index)
        })
        .unwrap();
    assert!(trace.calls[producer].complete);
    assert!(trace.calls[producer].results.iter().any(|result| matches!(result,
        CallResult::DefaultLeaf(source) if source.call == producer
            && source.evidence.leaf == crate::value::structural::DefaultLeaf::Sequence)));
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (returned, ready) = trace
        .return_fields(program, &references, main, &[], &meter)
        .unwrap();
    assert!(ready && !returned.is_empty());
    for source in returned {
        let ValueSource::MappedOutput(index) = source else {
            panic!("actual empty mapped container");
        };
        let output = &trace.mapped_outputs[index];
        assert!(output.layout == MapLayout::Sequence(0));
        assert!(output.elements.is_empty());
        assert!(
            trace.calls[output.call].complete
                && trace.calls[output.call].targets.is_empty()
        );
        assert!(
            matches!(output.source, ValueSource::DefaultLeaf(source) if source.call == producer)
        );
        assert!(trace
            .preflight_source(source, program, &references, &meter)
            .unwrap());
    }
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn inactive_map_from_an_actual_default_leaf_preserves_constructor_and_owner() {
    inactive_default_leaf(false);
}

#[test]
fn inactive_default_leaf_chain_preserves_first_input_and_latest_result() {
    inactive_default_leaf(true);
}

fn inactive_default_leaf(chain: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let final_mapping = if chain {
        "intermediate: Maybe<String> = input.value | map mapper\nmapper2: String -> Maybe<Bool> = _ => Nothing\nmapped: Maybe<Bool> = Maybe.then mapper2 intermediate"
    } else {
        "mapped: Maybe<String> = input.value | map mapper"
    };
    let text = alloc::format!("use host\ntype Input {{ value: Maybe<Integer> }}\nmapper: Integer -> String = value => {{ _ = host.echo value\n\"unused\" }}\ninput = Input\n{final_mapping}\nmapped");
    let code = Executable::check_source(
        &text,
        declarations,
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let definition = |label: &str| {
        code.0
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == label)
            .unwrap()
    };
    let input = definition("input");
    let mapper = definition("mapper");
    let mut control = Machine::new(None);
    let outcome = control.run(&code.0.program);
    let Outcome::Done(Ok(Value::Record(mapped_record))) = outcome else {
        panic!("original Nothing input must skip mapper and Host: {outcome:?}");
    };
    assert_eq!(mapped_record.constructor, 1);
    assert!(mapped_record.fields.is_empty());
    let Value::Record(input) = control
        .globals()
        .find(|(index, _)| *index == input)
        .unwrap()
        .1
    else {
        panic!("actual Input");
    };
    assert!(
        matches!(input.fields.as_slice(), [Value::Record(value)] if Rc::ptr_eq(value, &mapped_record))
    );
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admit::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let native = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == if chain {"then"} else {"map"})).unwrap();
    assert!(trace.calls.iter().any(|call| call.results.iter().any(|result|
        matches!(result, CallResult::DefaultLeaf(source) if matches!(source.evidence.leaf,
            crate::value::structural::DefaultLeaf::Record {constructor: 1, ..})))),
        "the actual input originates at an authenticated no-child Default call");
    let mapper = program.definitions[mapper].unwrap();
    assert!(trace.contexts.iter().any(|context| context.body == mapper));
    assert!(trace
        .contexts
        .iter()
        .filter(|context| context.body == mapper)
        .all(|context| context.entered_by.is_none()));
    if chain {
        let mapper2 = program.definitions[definition("mapper2")].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == mapper2));
        assert!(trace
            .contexts
            .iter()
            .filter(|context| context.body == mapper2)
            .all(|context| context.entered_by.is_none()));
    }
    assert!(trace.calls[native].targets.is_empty());
    assert!(
        trace.calls[native].complete,
        "known Nothing leaf input is complete without invoking mapper"
    );
    let output = trace.calls[native]
        .results
        .iter()
        .find_map(|result| {
            if let CallResult::NativeOutput(index) = result {
                Some(*index)
            } else {
                None
            }
        })
        .unwrap();
    assert!(
        matches!(trace.outputs[output].source, ValueSource::DefaultLeaf(_)),
        "native passthrough retains the actual Default producer owner"
    );
    if chain {
        assert_ne!(trace.outputs[output].origin, trace.outputs[output].call);
    }

    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (returned, ready) = trace
        .return_fields(program, &references, main, &[], &meter)
        .unwrap();
    assert!(
        ready
            && returned.iter().any(|source| matches!(source,
        ValueSource::NativeOutput(index) if *index == output))
    );
    let expected =
        typework::copy_type(trace.calls[native].shape.result(), &meter)
            .unwrap();
    assert!(trace.retain_callable_parts(program, &references, expected,
        &CallableParts::Return(main), &meter).unwrap(),
        "post-native-unwrapping leaf retention validates the changed phantom result schema");
    assert!(trace
        .preflight_source(
            ValueSource::NativeOutput(output),
            program,
            &references,
            &meter
        )
        .unwrap());
    let ValueSource::DefaultLeaf(producer) = trace.outputs[output].source
    else {
        unreachable!()
    };
    let complete = trace.calls[producer.call].complete;
    trace.calls[producer.call].complete = false;
    assert!(!trace
        .preflight_source(
            ValueSource::NativeOutput(output),
            program,
            &references,
            &meter
        )
        .unwrap());
    trace.calls[producer.call].complete = complete;
    let complete = trace.calls[native].complete;
    trace.calls[native].complete = false;
    assert!(!trace
        .preflight_source(
            ValueSource::NativeOutput(output),
            program,
            &references,
            &meter
        )
        .unwrap());
    trace.calls[native].complete = complete;

    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn written_default_function_target_yields_an_unsupplied_view() {
    let (machine, values, shapes) = stored_callback_fixture(
        "type Token: Default { n: Integer }\nimpl Token: Default { default = Token 1 }\ntype Holder: Default { value: Token }\nmake: () -> Token = _ => Token 2\nwrapper: () -> Holder = _ => Holder.default\n(wrapper, make)",
        &crate::decl::Declarations::new(),
    );
    let program = machine.program().unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let wrapper = traced_body(program, "wrapper");
    let mut tables = program.tables.borrow_mut();
    let prelude = Prelude::new(&tables);
    let mut roots = InputRoots::retained(&values[0], &tables, &meter).unwrap();
    let make = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "make")
        .unwrap();
    let member = tables
        .dispatch
        .iter()
        .position(|member| member.label == "default")
        .unwrap();
    let row = tables.dispatch[member].rows.iter().position(|row|
        matches!(row.receiver, hir::Type::Meaning {index, ..} if tables.meanings[index].label == "Token")
            && matches!(row.target, hir::Implementation::Definition { .. })).unwrap();
    // Mechanical corruption after checking: a source-valid Token.default
    // must produce Token, so it cannot name the unary function directly.
    let original = core::mem::replace(
        &mut tables.dispatch[member].rows[row].target,
        hir::Implementation::Definition {
            index: make,
            meanings: Vec::new(),
        },
    );
    drop(tables);
    roots
        .closure_parts(program, &shapes, &prelude, &meter)
        .unwrap();
    let references =
        machine::program_references(program, &shapes, &[wrapper], &meter)
            .unwrap();
    let mut trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let (sources, ready) = trace
        .return_fields(program, &references, trace.roots[0], &[0], &meter)
        .unwrap();
    assert!(ready, "the written child completes the record default");
    let [source @ ValueSource::DefaultPart(_)] = sources.as_slice() else {
        panic!("the field retains its function-valued default part");
    };
    let view = trace
        .view_state(*source, program, &shapes, &meter)
        .unwrap()
        .expect("the written default supplies a callable");
    program.tables.borrow_mut().dispatch[member].rows[row].target = original;
    assert_eq!(
        trace.view_body(&view, program).unwrap(),
        program.definitions[make].unwrap()
    );
    assert_eq!(view.supplied, 0);
}
