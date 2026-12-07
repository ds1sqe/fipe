use crate::hir::{self, Type};
use crate::value::{typework::Work, Reason};
use crate::vm::resource::{capture_predicate, predicate_meanings, Witnesses};
use alloc::{rc::Rc, vec, vec::Vec};

// These bytes are the admitted original generic Sorted runtime fixture.
pub const CAPTURE_SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Sorted<a> -> Integer = xs => host.after ()\napply = f x => f x\ngo = xs => apply keep xs\ngo (host.items ())\n";

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn predicate_witness_dictionary_preserves_empty_repeated_arguments_and_original_fuel(
) {
    let tables = hir::Tables::default();
    for (arguments, with_witness, expected, fuel) in [
        (vec![], true, vec![], 0),
        (
            vec![Type::Unit, Type::Unit],
            false,
            vec![Type::Unit, Type::Unit],
            4,
        ),
        (
            vec![Type::Parameter(0), Type::Parameter(0)],
            true,
            vec![Type::Unit, Type::Unit],
            10,
        ),
        (vec![Type::Parameter(0)], false, vec![Type::Parameter(0)], 2),
    ] {
        // Mechanical materializer control; source-owned remapping is covered
        // by the genuine retained Sorted guard projection test.
        let witnesses: Witnesses = if with_witness {
            Rc::from(vec![(
                0,
                Rc::new(crate::hir::owned::Meaning::new(Type::Unit)),
            )])
        } else {
            Rc::from([])
        };
        let ordinary = Work::new(Some(fuel));
        let result =
            predicate_meanings(&arguments, &witnesses, &tables, &ordinary)
                .unwrap();
        assert_eq!(result.0, expected);
        assert_eq!(ordinary.spent(), fuel);
        let meter = Rc::new(crate::meter::RunMeter::new(
            crate::meter::RunLimits::default(),
        ));
        let checked = Work::bounded_with_left(Rc::clone(&meter), Some(fuel));
        assert_eq!(
            predicate_meanings(&arguments, &witnesses, &tables, &checked)
                .unwrap()
                .0,
            expected
        );
        assert_eq!(checked.spent(), fuel);
        if fuel == 0 {
            assert_eq!(meter.charges(), crate::meter::Charges::default());
            continue;
        }
        for guarded in [false, true] {
            let meter = Rc::new(crate::meter::RunMeter::new(
                crate::meter::RunLimits::default(),
            ));
            let work = if guarded {
                Work::bounded_with_left(Rc::clone(&meter), Some(fuel - 1))
            } else {
                Work::new(Some(fuel - 1))
            };
            assert!(matches!(
                predicate_meanings(&arguments, &witnesses, &tables, &work),
                Err(Reason::Budget)
            ));
            assert_eq!(work.spent(), fuel - 1);
            assert_eq!(
                meter.exhausted(),
                None,
                "ordinary fuel exhaustion is not a proof bound"
            );
        }
        let used = meter.charges();
        let exact = crate::meter::RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        predicate_meanings(
            &arguments,
            &witnesses,
            &tables,
            &Work::bounded(Rc::new(crate::meter::RunMeter::new(exact))),
        )
        .unwrap();
        for bound in [
            crate::meter::RunBound::Nodes,
            crate::meter::RunBound::Edges,
            crate::meter::RunBound::Work,
        ] {
            let mut limits = exact;
            match bound {
                crate::meter::RunBound::Nodes => limits.nodes -= 1,
                crate::meter::RunBound::Edges => limits.edges -= 1,
                crate::meter::RunBound::Work => limits.work -= 1,
                crate::meter::RunBound::Members => unreachable!(),
            }
            let meter = Rc::new(crate::meter::RunMeter::new(limits));
            assert!(matches!(
                predicate_meanings(
                    &arguments,
                    &witnesses,
                    &tables,
                    &Work::bounded(Rc::clone(&meter))
                ),
                Err(Reason::Budget)
            ));
            assert_eq!(meter.exhausted(), Some(bound));
        }
    }
}

fn capture_test_parameters(
    predicate: &hir::Predicate,
    test: usize,
) -> Vec<usize> {
    let mut predicates = vec![predicate];
    let mut types = Vec::new();
    while let Some(predicate) = predicates.pop() {
        match predicate {
            hir::Predicate::Test { index, meanings } if *index == test => {
                types.extend(meanings);
            }
            hir::Predicate::Function { parameter, result } => {
                predicates.extend([parameter.as_ref(), result.as_ref()]);
            }
            hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                predicates.extend(parts);
            }
            hir::Predicate::Not(inner) => predicates.push(inner),
            _ => {}
        }
    }
    let mut parameters = Vec::new();
    while let Some(ty) = types.pop() {
        match ty {
            Type::Parameter(id) => parameters.push(*id),
            Type::Meaning { arguments, .. }
            | Type::Tuple(arguments)
            | Type::Packed(arguments)
            | Type::All(arguments)
            | Type::Sum(arguments) => types.extend(arguments),
            Type::Array { element, length } => {
                types.extend([element.as_ref(), length.as_ref()]);
            }
            Type::Function { parameter, result } => {
                types.extend([parameter.as_ref(), result.as_ref()]);
            }
            Type::Not(inner) => types.push(inner),
            Type::Unit | Type::Session(_) | Type::Number(_) => {}
        }
    }
    parameters.sort_unstable();
    parameters.dedup();
    parameters
}

fn checked_capture_template(
) -> (crate::mir::Program, hir::Predicate, Vec<usize>, Vec<usize>) {
    let mut host = crate::decl::Declarations::new();
    host.module(
        "host",
        "pub items: () -> Vec<Integer>\npub after: () -> Integer\n",
    )
    .unwrap();
    let module = crate::parse::parse(crate::lex::lex(CAPTURE_SOURCE)).unwrap();
    let unit = crate::check::check(
        &module,
        &host,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let program = crate::check::program(&unit);
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "main"
                && CAPTURE_SOURCE.get(test.span.start..test.span.end)
                    == Some("is_sorted self"))
            .then_some(index)
        })
        .collect();
    assert_eq!(tests.len(), 1, "actual source-owned Sorted test");
    let test = tests[0];
    assert!(
        program.tests[test].is_some(),
        "semantic test has an emitted body"
    );
    let mut found = Vec::new();
    for body in &program.bodies {
        for block in &body.blocks {
            for (statement_index, statement) in
                block.statements.iter().enumerate()
            {
                let crate::mir::Statement::Enter { entry, .. } = statement
                else {
                    continue;
                };
                let predicate = &tables.entries[*entry].predicate;
                if !matches!(predicate, hir::Predicate::Function { .. }) {
                    continue;
                }
                let ids = capture_test_parameters(predicate, test);
                if !ids.is_empty()
                    && ids.iter().all(|id| body.hidden.contains(id))
                {
                    found.push((
                        predicate.clone(),
                        body.hidden.clone(),
                        ids,
                        body.node,
                        block.nodes[statement_index],
                    ));
                }
            }
        }
    }
    assert_eq!(
        found.len(),
        1,
        "one actual creator Enter for the source-owned Sorted test"
    );
    let (predicate, hidden, ids, body_node, enter_node) = found.pop().unwrap();
    let creator = &tables.nodes[body_node];
    assert_eq!(tables.namespaces[creator.namespace], "main");
    assert_eq!(
        CAPTURE_SOURCE.get(creator.span.start..creator.span.end),
        Some("xs => apply keep xs")
    );
    let site = &tables.nodes[enter_node];
    assert_eq!(tables.namespaces[site.namespace], "main");
    let expected_start =
        CAPTURE_SOURCE.find("apply keep xs").unwrap() + "apply ".len();
    assert_eq!(site.span.start, expected_start);
    assert_eq!(site.span.end, expected_start + "keep".len());
    assert_eq!(
        CAPTURE_SOURCE.get(site.span.start..site.span.end),
        Some("keep")
    );
    drop(tables);
    (program, predicate, hidden, ids)
}

#[test]
fn checked_predicate_capture_rejects_missing_creator_bindings() {
    let (program, predicate, hidden, ids) = checked_capture_template();
    let tables = program.tables.borrow();
    let integers: Vec<_> = tables
        .meanings
        .iter()
        .enumerate()
        .filter_map(|(index, meaning)| {
            (meaning.label == "Integer"
                && tables.namespaces[meaning.namespace] == "prelude")
                .then_some(index)
        })
        .collect();
    assert_eq!(
        integers.len(),
        1,
        "unique Integer meaning in unchanged fixture"
    );
    let integer = Type::Meaning {
        index: integers[0],
        arguments: vec![],
    };
    let meanings = vec![integer; hidden.len()];
    let work = Work::new(None);
    let captured =
        capture_predicate(&predicate, true, &hidden, &meanings, &tables, &work)
            .unwrap();
    let mut actual: Vec<_> = captured.iter().map(|(id, _)| *id).collect();
    actual.sort_unstable();
    assert_eq!(actual, ids, "capture exactly real Test demands");
    assert!(work.spent() > 0);
    let position = hidden.iter().position(|id| *id == ids[0]).unwrap();
    let mut missing_hidden = hidden.clone();
    let mut missing_meanings = meanings.clone();
    missing_hidden.remove(position);
    missing_meanings.remove(position);
    for (bindings, values) in [
        (&missing_hidden[..], &missing_meanings[..]),
        (&hidden[..], &meanings[..position]),
    ] {
        let work = Work::new(None);
        let result = capture_predicate(
            &predicate, true, bindings, values, &tables, &work,
        );
        assert!(
            matches!(result, Err(Reason::Host(message)) if message == "missing predicate witness")
        );
        assert!(work.spent() > 0);
    }
    let work = Work::new(None);
    let unused =
        capture_predicate(&predicate, false, &[], &[], &tables, &work).unwrap();
    assert!(
        unused.is_empty(),
        "Run does not descend a Function template"
    );
    let mut tail = &predicate;
    while let hir::Predicate::Function { result, .. } = tail {
        tail = result;
    }
    assert!(!matches!(tail, hir::Predicate::Function { .. }));
    let work = Work::new(None);
    let unused =
        capture_predicate(tail, true, &[], &[], &tables, &work).unwrap();
    assert!(
        unused.is_empty(),
        "Entry does not execute a scalar result tail"
    );
}
