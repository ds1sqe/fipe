//! Generic written host members called directly, packed or by a factory.

// Historical generic written-member programs, preserved without rewriting.
const HOST41_LIBRARY: &str = "use effects\npub type Probe where self.inspect: Integer\npub type Box<T>: Probe { pub value: T }\nimpl Box<T>: Probe { inspect: Self -> Integer = self => effects.tick }\npub factory: Box<Integer> -> Integer = value => value.inspect";
const HOST41_DECLARED: &str = "pub type Probe where self.inspect: Integer\npub type Box<T>: Probe { pub value: T }\nimpl Box<T>: Probe { inspect: (self: Self) -> Integer }";
const HOST41_DIRECT: &str =
    "use probe\nx: probe.Box<Integer> = probe.Box 1\nx.inspect";
const HOST41_PACKED: &str = "use probe\ninspect: probe.Probe -> Integer = value => value.inspect\nx: probe.Probe = probe.Box 1\ninspect x";
const HOST41_FACTORY: &str = "use probe\nprobe.factory (probe.Box 1)";

#[derive(Clone, Copy, Debug)]
enum Host41Origin {
    Host,
    File,
    Local,
    Declared,
}
fn host41_program(origin: Host41Origin, source: &str) -> fipe::mir::Program {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("effects", "pub tick: Integer").unwrap();
    let files = match origin {
        Host41Origin::Host => {
            declarations.module("probe", HOST41_LIBRARY).unwrap();
            Vec::new()
        }
        Host41Origin::Declared => {
            declarations.module("probe", HOST41_DECLARED).unwrap();
            Vec::new()
        }
        Host41Origin::File => vec![(
            "probe".into(),
            fipe::parse::parse(fipe::lex::lex(HOST41_LIBRARY)).unwrap(),
        )],
        Host41Origin::Local => Vec::new(),
    };
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let unit = fipe::check::check(
        &module,
        &declarations,
        &files,
        fipe::check::Options::default(),
    )
    .unwrap_or_else(|errors| panic!("{origin:?}: {errors:?}"));
    fipe::check::program(&unit)
}
#[derive(Clone, Copy, Debug)]
enum Host41Route {
    Direct,
    Packed,
    Factory,
}
fn host41_definition(
    program: &fipe::mir::Program,
    namespace: &str,
    label: &str,
    origin: Host41Origin,
    route: Host41Route,
) -> (usize, usize) {
    let tables = program.tables.borrow();
    let definitions: Vec<_> = tables
        .definitions
        .iter()
        .enumerate()
        .filter_map(|(index, definition)| {
            (definition.label == label
                && tables.namespaces[definition.namespace] == namespace)
                .then_some(index)
        })
        .collect();
    let [index] = definitions.as_slice() else {
        panic!("{origin:?}/{route:?}: exact {namespace}.{label} definition");
    };
    let body = program.definitions[*index].unwrap_or_else(|| {
        panic!("{origin:?}/{route:?}: compiled {namespace}.{label} body")
    });
    assert!(body < program.bodies.len(), "{origin:?}/{route:?}");
    (*index, body)
}
fn host41_call(
    program: &fipe::mir::Program,
    body_index: usize,
    callee: &fipe::mir::Callee,
    origin: Host41Origin,
    route: Host41Route,
) {
    assert!(
        program.bodies[body_index].blocks.iter().any(|block| {
            matches!(&block.terminator,
                fipe::mir::Terminator::Call { callee: actual, .. }
                    if actual == callee)
        }),
        "{origin:?}/{route:?}: actual MIR call {body_index} -> {callee:?}"
    );
}
fn host41_packed_rows(
    program: &fipe::mir::Program,
    meaning: usize,
    definition: usize,
    origin: Host41Origin,
    route: Host41Route,
) {
    let tables = program.tables.borrow();
    let targets: Vec<_> = tables
        .dispatch
        .iter()
        .filter(|dispatch| dispatch.label == "inspect")
        .flat_map(|dispatch| &dispatch.rows)
        .filter(|row| {
            matches!(&row.receiver,
                fipe::hir::Type::Meaning { index, .. } if *index == meaning)
        })
        .map(|row| &row.target)
        .collect();
    assert!(
        !targets.is_empty(),
        "{origin:?}/{route:?}: actual dynamic Box inspect row"
    );
    for target in targets {
        assert!(
            matches!(target,
                fipe::hir::Implementation::Definition { index, .. }
                    if *index == definition),
            "{origin:?}/{route:?}: row -> inspect definition: {target:?}"
        );
    }
}
fn host41_selection(
    program: &fipe::mir::Program,
    origin: Host41Origin,
    route: Host41Route,
) -> usize {
    let tables = program.tables.borrow();
    let namespace = if matches!(origin, Host41Origin::Local) {
        "main"
    } else {
        "probe"
    };
    let meanings: Vec<_> = tables
        .meanings
        .iter()
        .enumerate()
        .filter_map(|(index, meaning)| {
            (meaning.label == "Box"
                && tables.namespaces[meaning.namespace] == namespace)
                .then_some(index)
        })
        .collect();
    let [meaning] = meanings.as_slice() else {
        panic!("{origin:?}/{route:?}: exact Box owner");
    };
    if matches!(origin, Host41Origin::Declared) {
        let declared: Vec<_> = tables
            .declarations
            .iter()
            .enumerate()
            .filter_map(|(index, declaration)| {
                (declaration.label == "inspect"
                    && tables.namespaces[declaration.namespace] == "probe")
                    .then_some(index)
            })
            .collect();
        let [declared] = declared.as_slice() else {
            panic!("{origin:?}/{route:?}: actual supplied inspect");
        };
        host41_call(
            program,
            program.main,
            &fipe::mir::Callee::Host(*declared),
            origin,
            route,
        );
    } else {
        let (definition, body) =
            host41_definition(program, namespace, "inspect", origin, route);
        match route {
            Host41Route::Direct => host41_call(
                program,
                program.main,
                &fipe::mir::Callee::Body(body),
                origin,
                route,
            ),
            Host41Route::Factory => {
                let (_, factory) = host41_definition(
                    program, namespace, "factory", origin, route,
                );
                host41_call(
                    program,
                    program.main,
                    &fipe::mir::Callee::Body(factory),
                    origin,
                    route,
                );
                host41_call(
                    program,
                    factory,
                    &fipe::mir::Callee::Body(body),
                    origin,
                    route,
                );
            }
            Host41Route::Packed => {
                host41_packed_rows(
                    program, *meaning, definition, origin, route,
                );
            }
        }
    }
    *meaning
}
fn host41_observe(origin: Host41Origin, source: &str, route: Host41Route) {
    let mut callbacks = 0;
    // No Machine exists before public registration/checking/compilation finish.
    let program = host41_program(origin, source);
    assert_eq!(callbacks, 0);
    let mut machine = fipe::vm::Machine::new(Some(100_000));
    let fipe::embed::Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("{origin:?}: {route:?}: expected exactly one callback");
    };
    let joined = machine.program().unwrap();
    let meaning = host41_selection(joined, origin, route);
    let tables = joined.tables.borrow();
    let declaration = &tables.declarations[declaration];
    if matches!(origin, Host41Origin::Declared) {
        assert_eq!(tables.namespaces[declaration.namespace], "probe");
        assert_eq!(declaration.label, "inspect");
        let [fipe::value::Value::Record(receiver)] = arguments.as_slice()
        else {
            panic!("actual supplied receiver");
        };
        assert_eq!(receiver.meaning, meaning);
        assert_eq!(receiver.fields, [fipe::value::Value::Int(1)]);
    } else {
        assert_eq!(tables.namespaces[declaration.namespace], "effects");
        assert_eq!(declaration.label, "tick");
        assert!(arguments.is_empty());
    }
    drop(tables);
    callbacks += 1;
    assert_eq!(
        machine.reply(
            &program,
            fipe::embed::Reply::Value(Ok(fipe::value::Value::Int(41)))
        ),
        fipe::embed::Outcome::Done(Ok(fipe::value::Value::Int(41)))
    );
    assert_eq!(callbacks, 1);
}
#[test]
fn original_generic_host_written_members_execute_direct_packed_and_factory() {
    for origin in [Host41Origin::Host, Host41Origin::File] {
        host41_observe(origin, HOST41_DIRECT, Host41Route::Direct);
        host41_observe(origin, HOST41_PACKED, Host41Route::Packed);
        host41_observe(origin, HOST41_FACTORY, Host41Route::Factory);
    }
    let local = format!(
        "{}\nx: Box<Integer> = Box 1\nx.inspect",
        HOST41_LIBRARY.replace("pub ", "")
    );
    host41_observe(Host41Origin::Local, &local, Host41Route::Direct);
    host41_observe(Host41Origin::Declared, HOST41_DIRECT, Host41Route::Direct);
}
