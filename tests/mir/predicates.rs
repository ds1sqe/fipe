//! Predicate witnesses and their instantiation at each use.

use super::*;

fn predicate_conformance_program(
    source: &str,
) -> (fipe::typed::Typed, hir::Unit, mir::Program) {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub items: () -> Vec<Integer>\npub after: () -> Integer\n",
        )
        .expect("original Host declarations");
    let module = parse(lex(source)).expect("conformance source parses");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("conformance source resolves");
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "inference: {errors:?}\n{source}");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap_or_else(|errors| panic!("checking: {errors:?}\n{source}"));
    let program = check::program(&unit);
    (typed, unit, program)
}

#[derive(Debug)]
struct PredicateConformanceEntry {
    entry: usize,
    body: usize,
    producer: usize,
    local: bool,
    path: Vec<hir::Projection>,
    arguments: Vec<hir::Type>,
}

fn predicate_conformance_entries(
    source: &str,
    unit: &hir::Unit,
    program: &mir::Program,
) -> Vec<PredicateConformanceEntry> {
    let tables = unit.tables();
    let main = tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .expect("main namespace");
    let test = tables
        .tests
        .iter()
        .position(|test| {
            test.namespace == main
                && source.get(test.span.start..test.span.end)
                    == Some("is_sorted self")
        })
        .expect("actual Sorted test source identity");
    let test_body = program.tests[test]
        .expect("Sorted test is actually reached by lowering");
    println!(
        "Sorted test {test} formal IDs {:?}, body {test_body} hidden {:?}",
        tables.tests[test].parameters, program.bodies[test_body].hidden
    );
    let mut found = Vec::new();
    for (body_index, body) in program.bodies.iter().enumerate() {
        for block in &body.blocks {
            for (statement_index, statement) in
                block.statements.iter().enumerate()
            {
                let mir::Statement::Enter { entry, value } = statement else {
                    continue;
                };
                let recorded = &tables.entries[*entry];
                let arguments =
                    predicate_conformance_entry(&recorded.predicate, test);
                if arguments.is_empty() {
                    continue;
                }
                let node = block.nodes[statement_index];
                let hir::Kind::Enter {
                    entry: actual_entry,
                    value: producer,
                } = &tables.nodes[node].kind
                else {
                    panic!("MIR entry must retain actual IR Enter node {node}")
                };
                assert_eq!(actual_entry, entry);
                let local = matches!(value, mir::Operand::Local(_));
                if matches!(recorded.predicate, hir::Predicate::Function { .. })
                {
                    assert!(
                        local,
                        "compiler materializes a top Function entry as a Local"
                    );
                }
                println!("entry {entry} path {:?}, predicate {:?}, producer {producer} kind {:?} span {:?} type {:?}, body {body_index} hidden {:?}, operand {value:?}, arguments {arguments:?}", recorded.path, recorded.predicate, tables.nodes[*producer].kind, tables.nodes[*producer].span, tables.nodes[*producer].ty, body.hidden);
                found.push(PredicateConformanceEntry {
                    entry: *entry,
                    body: body_index,
                    producer: *producer,
                    local,
                    path: recorded.path.clone(),
                    arguments,
                });
            }
        }
    }
    assert!(
        !found.is_empty(),
        "actual Sorted Enter/MIR associations required"
    );
    found
}

#[test]
fn predicate_witness_conformance_original_sorted_entries() {
    const GENERIC: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Sorted<a> -> Integer = xs => host.after ()\napply = f x => f x\ngo = xs => apply keep xs\ngo (host.items ())\n";
    const CONCRETE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nx: Sorted<Integer> = host.items ()\nhost.after ()\n";
    for (generic, source) in [(true, GENERIC), (false, CONCRETE)] {
        let (typed, unit, program) = predicate_conformance_program(source);
        let entries = predicate_conformance_entries(source, &unit, &program);
        let tables = unit.tables();
        if generic {
            let start = source.find("go =").unwrap();
            let site = (start, start + 2);
            assert_eq!(
                typed.body_parameters[&site].len(),
                1,
                "original go has one generic body parameter"
            );
            assert_eq!(
                typed.hidden[&site],
                [0],
                "only the original predicate parameter is required"
            );
            let definition = tables
                .definitions
                .iter()
                .position(|definition| {
                    definition.label == "go" && definition.span.start == start
                })
                .expect("semantic go definition");
            let body =
                program.definitions[definition].expect("go body is reached");
            let mut actual = 0;
            for observed in
                entries.iter().filter(|observed| observed.body == body)
            {
                assert!(matches!(
                    tables.entries[observed.entry].predicate,
                    hir::Predicate::Function { .. }
                ));
                for argument in &observed.arguments {
                    let hir::Type::Parameter(parameter) = argument else {
                        panic!("generic Test argument: {argument:?}")
                    };
                    assert!(tables.definitions[definition]
                        .parameters
                        .contains(parameter));
                    assert!(program.bodies[body].hidden.contains(parameter), "actual creator must transport Test argument {parameter}");
                    actual += 1;
                }
            }
            assert!(
                actual > 0,
                "go's actual Function entry, not another body's entry"
            );
        } else {
            let integer = tables
                .meanings
                .iter()
                .position(|meaning| {
                    tables.namespaces[meaning.namespace] == "prelude"
                        && meaning.label == "Integer"
                })
                .expect("actual Integer meaning");
            for argument in
                entries.iter().flat_map(|observed| &observed.arguments)
            {
                assert_eq!(
                    argument,
                    &hir::Type::Meaning {
                        index: integer,
                        arguments: Vec::new()
                    }
                );
            }
        }
    }
}

#[test]
fn predicate_witness_conformance_tuple_arguments_keep_creator_validation() {
    const SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\ntake: Ord a => (Sorted<a> * Integer) -> Integer = pair => host.after ()\ngo = xs => take (xs, 0)\ngo (host.items ())\n";
    let (typed, unit, program) = predicate_conformance_program(SOURCE);
    let entries = predicate_conformance_entries(SOURCE, &unit, &program);
    let tables = unit.tables();
    let start = SOURCE.find("go =").unwrap();
    let site = (start, start + 2);
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "go" && definition.span.start == start
        })
        .expect("go definition");
    let body = program.definitions[definition].expect("go body");
    let tuple_start = SOURCE.find("(xs, 0)").unwrap();
    let tuple = tables.nodes.iter().position(|node| {
        node.span.start == tuple_start && matches!(&node.kind, hir::Kind::Tuple(parts) if parts.len() == 2)
    }).expect("the actual tuple supplied to take");
    let hir::Kind::Tuple(parts) = &tables.nodes[tuple].kind else {
        unreachable!()
    };
    let first = predicate_conformance_local_root(&tables, parts[0]);
    let hir::Type::Meaning {
        index,
        arguments: element,
    } = &tables.nodes[first].ty
    else {
        panic!("actual xs Vec type")
    };
    assert_eq!(tables.meanings[*index].label, "Vec");
    assert_eq!(
        tables.namespaces[tables.meanings[*index].namespace],
        "prelude"
    );
    let mut actual = 0;
    let mut direct = 0;
    for observed in entries.iter().filter(|observed| observed.body == body) {
        assert_eq!(
            &observed.arguments, element,
            "Sorted tests the actual Vec element type"
        );
        for argument in &observed.arguments {
            let hir::Type::Parameter(parameter) = argument else {
                panic!("tuple argument Test parameter {argument:?}")
            };
            let position = tables.definitions[definition]
                .parameters
                .iter()
                .position(|known| known == parameter)
                .expect("every retained Test parameter belongs to its creator");
            assert!(typed.hidden[&site].contains(&position));
            assert!(program.bodies[body].hidden.contains(parameter));
            actual += 1;
        }
        if observed.path.is_empty() {
            let producer =
                predicate_conformance_local_root(&tables, observed.producer);
            assert_eq!(
                producer, first,
                "retained validation is on the tuple's actual first operand"
            );
            assert!(observed.local);
            direct += 1;
        }
    }
    assert!(
        actual > 0 && direct > 0,
        "actual Sorted validation of the tuple's xs operand must remain"
    );
    // Canonical facts make own==limit elide the former duplicate Part(0) gate.
    // Genuine nonempty projection is covered separately, not inferred here.
}

fn predicate_conformance_local_root(
    tables: &hir::Tables,
    mut node: usize,
) -> usize {
    for _ in 0..=tables.nodes.len() {
        match tables.nodes[node].kind {
            hir::Kind::Enter { value, .. }
            | hir::Kind::Cast { value, .. }
            | hir::Kind::Pack { value, .. } => node = value,
            hir::Kind::Local { .. } => return node,
            ref kind => panic!(
                "expected the actual local under validation wrappers: {kind:?}"
            ),
        }
    }
    panic!("cyclic validation wrappers")
}

const PREDICATE_FACT_SORTED: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\n";

fn predicate_fact_creator_arguments(source: &str, declarations_text: &str) {
    predicate_fact_named_creator_arguments(source, declarations_text, "go");
}

fn predicate_fact_named_creator_arguments(
    source: &str,
    declarations_text: &str,
    label: &str,
) {
    let mut declarations = Declarations::new();
    declarations
        .module("host", declarations_text)
        .expect("fact ownership Host declarations");
    let module = parse(lex(source)).expect("fact ownership source parses");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("fact ownership resolves");
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(
        errors.is_empty(),
        "fact ownership inference: {errors:?}\n{source}"
    );
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap_or_else(|errors| {
                panic!("fact ownership check: {errors:?}\n{source}")
            });
    let program = check::program(&unit);
    let entries = predicate_conformance_entries(source, &unit, &program);
    let tables = unit.tables();
    let start = source.find(&format!("{label} =")).unwrap();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == label && definition.span.start == start
        })
        .expect("go definition identity");
    let body = program.definitions[definition].expect("go body");
    let mut actual = 0;
    for entry in entries.iter().filter(|entry| entry.body == body) {
        for argument in &entry.arguments {
            let hir::Type::Parameter(parameter) = argument else {
                panic!("generic fact must use go's parameter, not an outer concrete type: {argument:?}")
            };
            let position = tables.definitions[definition]
                .parameters
                .iter()
                .position(|known| known == parameter)
                .expect("fact Test uses the actual creator binder");
            assert!(
                typed.hidden[&(start, start + label.len())].contains(&position)
            );
            assert!(program.bodies[body].hidden.contains(parameter));
            actual += 1;
        }
    }
    assert!(
        actual > 0,
        "actual caller guard must retain the returned/aliased Sorted contract"
    );
}

#[test]
fn generic_predicate_facts_instantiate_each_alias_at_its_read() {
    let source = format!("{PREDICATE_FACT_SORTED}keep: Ord a => Sorted<a> -> Integer = xs => host.after ()\napply = f x => f x\nh = keep\ngo = xs => apply h xs\ngo (host.items ())\n");
    predicate_fact_creator_arguments(
        &source,
        "pub items: () -> Vec<Integer>\npub after: () -> Integer\n",
    );
}

#[test]
fn generic_predicate_facts_keep_independent_nested_annotation_binders() {
    let declarations = "pub items: () -> Vec<Integer>\npub texts: () -> Vec<String>\npub after: () -> Integer\n";
    for (outer, input) in
        [("\"outer\"", "host.items ()"), ("7", "host.texts ()")]
    {
        let source = format!("{PREDICATE_FACT_SORTED}apply = f x => f x\nouter: Ord b => a -> Sorted<b> -> Integer = _ => {{\n inner: Ord a => Sorted<a> -> Integer = xs => 0\n inner\n}}\ngo = xs => apply (outer {outer}) xs\ngo ({input})\n");
        predicate_fact_creator_arguments(&source, declarations);
    }
}

#[test]
fn generic_predicate_facts_keep_same_unit_instantiations_in_both_orders() {
    let declarations = "pub items: () -> Vec<Integer>\npub texts: () -> Vec<String>\npub after: () -> Integer\n";
    let ints = "ints = xs => apply (outer \"outer\") xs\n";
    let texts = "texts = xs => apply (outer 7) xs\n";
    for (first, second, uses) in [
        (ints, texts, "(ints (host.items ()), texts (host.texts ()))"),
        (texts, ints, "(texts (host.texts ()), ints (host.items ()))"),
    ] {
        let source = format!("{PREDICATE_FACT_SORTED}apply = f x => f x\nouter: Ord b => a -> Sorted<b> -> Integer = _ => {{\n inner: Ord a => Sorted<a> -> Integer = xs => 0\n inner\n}}\n{first}{second}{uses}\n");
        predicate_fact_named_creator_arguments(&source, declarations, "ints");
        predicate_fact_named_creator_arguments(&source, declarations, "texts");
    }
}

fn predicate_session_accept(
    session: &mut fipe::session::Session,
    source: &str,
) -> fipe::session::Report {
    use fipe::embed::Outcome;
    let Outcome::Done(report) = session.line(source) else {
        panic!("checking declarations must not request the Host")
    };
    assert!(
        report.diagnostics.is_empty(),
        "{source}: {:?}",
        report.diagnostics
    );
    assert!(report.accepted.is_some());
    report
}

#[test]
fn generic_predicate_facts_read_the_exact_prior_session_owner() {
    const SOURCE: &str = "go = xs => apply keep xs";
    use fipe::{
        resolve::{Origin, Target},
        session::Session,
    };

    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub items: () -> Vec<Integer>\npub after: () -> Integer\n",
        )
        .unwrap();
    let mut session = Session::new(declarations);
    let initial = predicate_session_accept(&mut session, PREDICATE_FACT_SORTED);
    let initial_unit = initial.unit.expect("Sorted source unit");
    let test = initial_unit
        .tables()
        .tests
        .iter()
        .position(|test| {
            PREDICATE_FACT_SORTED.get(test.span.start..test.span.end)
                == Some("is_sorted self")
        })
        .expect("actual prior Sorted test source");
    let keep = predicate_session_accept(
        &mut session,
        "keep: Ord a => Sorted<a> -> Integer = xs => host.after ()",
    );
    predicate_session_accept(&mut session, "apply = f x => f x");
    let report = predicate_session_accept(&mut session, SOURCE);
    let start = report.offset;
    let read = report.offset + SOURCE.find("keep").unwrap();
    let module = report.module.as_ref().unwrap();
    let fipe::ast::Node::Expr(id) = module.at(read).expect("actual keep read")
    else {
        panic!("keep read expression")
    };
    assert!(
        matches!(
            report.resolved.as_ref().unwrap().expr(id),
            Some(Target::Local { .. })
        ),
        "the regression specifically uses a resolver Local for a prior line"
    );
    let typed = report.typed.as_ref().unwrap();
    let read_span = module.expr(id).unwrap().span;
    let fipe::typed::Selected::Value {
        origin: Origin::Line(_),
        site,
    } = &typed.selected[&(read_span.start, read_span.end)]
    else {
        panic!("actual selected owner must be the prior accepted line")
    };
    assert!(
        site.start >= keep.offset && site.end <= keep.offset + "keep".len()
    );
    let unit = report.unit.as_ref().unwrap();
    let program = check::program(unit);
    let tables = unit.tables();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "go" && definition.span.start == start
        })
        .expect("this line's go definition");
    let body = program.definitions[definition].expect("go body");
    let mut actual = 0;
    for statement in program.bodies[body]
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
    {
        let mir::Statement::Enter { entry, .. } = statement else {
            continue;
        };
        for argument in
            predicate_conformance_entry(&tables.entries[*entry].predicate, test)
        {
            let hir::Type::Parameter(parameter) = argument else {
                panic!("generic prior-line contract")
            };
            let position = tables.definitions[definition].parameters.iter().position(|known| *known == parameter).expect("prior fact was instantiated to this creator, not the prior scheme's Var ID");
            assert!(typed.hidden[&(start, start + 2)].contains(&position));
            assert!(program.bodies[body].hidden.contains(&parameter));
            actual += 1;
        }
    }
    assert!(
        actual > 0,
        "actual prior-Sorted Function entry in this line's go"
    );
}

fn predicate_annotated_go_site(
    module: &fipe::ast::Module,
) -> fipe::token::Span {
    module
        .entries
        .iter()
        .find_map(|entry| {
            let fipe::ast::Entry::Line(id) = entry else {
                return None;
            };
            let fipe::ast::ExprKind::Bind {
                pattern,
                annotation: Some(_),
                ..
            } = &module.expr(*id)?.kind
            else {
                return None;
            };
            let pattern = module.pattern(*pattern)?;
            let fipe::ast::PatternKind::Name(name) = &pattern.kind else {
                return None;
            };
            (name.segments.as_slice() == ["go"]).then_some(name.span)
        })
        .expect("actual annotated go binding, not a literal go-equals search")
}

#[test]
fn predicate_witness_conformance_unknown_tuple_result_keeps_projection() {
    const SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\ngo: Ord a => a -> (Vec<a> * Integer) = seed => {\n pair: (Sorted<a> * Integer) = host.pair seed\n pair\n}\ngo 7\n";
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub pair: a -> (Vec<a> * Integer)\n")
        .expect("public generic tuple producer");
    let module = parse(lex(SOURCE)).expect("generic projected Sorted source");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("projected source resolves");
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "projection inference: {errors:?}");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap_or_else(|errors| panic!("projection check: {errors:?}"));
    let program = check::program(&unit);
    let entries = predicate_conformance_entries(SOURCE, &unit, &program);
    let site = predicate_annotated_go_site(&module);
    let tables = unit.tables();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| {
            definition.label == "go" && definition.span == site
        })
        .expect("generic go definition");
    let body =
        program.definitions[definition].expect("go body is actually lowered");
    let mut actual = 0;
    for observed in entries.iter().filter(|entry| {
        entry.body == body && entry.path == [hir::Projection::Part(0)]
    }) {
        assert!(observed.local, "the projected whole tuple occupies a Local");
        let hir::Kind::Call { callee, .. } =
            tables.nodes[observed.producer].kind
        else {
            panic!("entry's actual child must be the unknown Host tuple Call")
        };
        let hir::Kind::Declared(declaration) = tables.nodes[callee].kind else {
            panic!("actual Host pair callee")
        };
        assert_eq!(tables.declarations[declaration].label, "pair");
        assert_eq!(
            tables.namespaces[tables.declarations[declaration].namespace],
            "host"
        );
        let Type::Tuple(parts) = &tables.nodes[observed.producer].ty else {
            panic!("actual whole tuple producer type")
        };
        assert_eq!(parts.len(), 2);
        let hir::Type::Meaning { index, arguments } = &parts[0] else {
            panic!("actual tuple's Vec component")
        };
        assert_eq!(tables.meanings[*index].label, "Vec");
        assert_eq!(
            tables.namespaces[tables.meanings[*index].namespace],
            "prelude"
        );
        assert_eq!(
            &observed.arguments, arguments,
            "Sorted argument is exactly this tuple component's element type"
        );
        assert!(!matches!(
            tables.entries[observed.entry].predicate,
            hir::Predicate::Function { .. }
        ));
        for argument in &observed.arguments {
            let hir::Type::Parameter(parameter) = argument else {
                panic!("generic projected Test argument: {argument:?}")
            };
            let position = tables.definitions[definition]
                .parameters
                .iter()
                .position(|known| known == parameter)
                .expect("projected Test belongs to actual creator");
            assert!(typed.hidden[&(site.start, site.end)].contains(&position));
            assert!(program.bodies[body].hidden.contains(parameter));
            actual += 1;
        }
    }
    assert!(
        actual > 0,
        "genuine nonempty Part(0) Sorted entry on unknown Host tuple result"
    );
}
