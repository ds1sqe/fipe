//! Generic witnesses required by packed values, bound members and defaults.

use super::*;

#[test]
fn pack_hidden_tracks_source_parameters_without_forcing_unused_phantoms() {
    let source = "type Phantom<T>: Eq {}\npack: Phantom<a> -> Eq = p => p\nignore: Phantom<a> -> Integer = _ => 1\np: Phantom<Integer> = Phantom {}\n(pack p, ignore p)";
    let module = parse(lex(source)).unwrap();
    let declarations = Declarations::new();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "{errors:?}");
    let pack = source.find("pack:").unwrap();
    let ignore = source.find("ignore:").unwrap();
    let pack = (pack, pack + 4);
    let ignore = (ignore, ignore + 6);
    assert_eq!(typed.schemes[&pack].variables.len(), 1);
    assert_eq!(typed.body_parameters[&pack].len(), 1);
    assert!(typed
        .casts
        .iter()
        .flatten()
        .any(|cast| cast.row == fipe::typed::CastRow::Pack));
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut tags = Vec::new();
    for body in &program.bodies {
        for statement in body.blocks.iter().flat_map(|block| &block.statements)
        {
            if let mir::Statement::Assign(
                _,
                mir::Rvalue::Pack {
                    tag: hir::Type::Meaning { arguments, .. },
                    ..
                },
            ) = statement
            {
                let [hir::Type::Parameter(parameter)] = arguments.as_slice()
                else {
                    panic!("generic Phantom tag: {arguments:?}")
                };
                tags.push((*parameter, body.hidden.clone()));
            }
        }
    }
    assert_eq!(tags.len(), 1);
    assert_eq!(
        typed.hidden[&pack],
        [0],
        "actual Pack source reads its phantom parameter"
    );
    assert!(typed.hidden[&ignore].is_empty());
    assert_eq!(tags[0].1, [tags[0].0]);
}

#[test]
fn bound_member_head_is_a_hidden_dispatch_witness_but_unused_phantom_is_not() {
    let mut declarations = Declarations::new();
    declarations.module("host", "pub get: () -> a").unwrap();
    let module=parse(lex("use host\ntype W<T> { value: T }\nimpl W<a> { op: Self -> a = self => host.get () }\nget = w => w.op\nunused = x => ()\nget (W 1)")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let tables = program.tables.borrow();
    let get = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "get")
        .unwrap();
    let body = &program.bodies[program.definitions[get].unwrap()];
    assert_eq!(body.hidden.len(), 2);
    assert_eq!(body.locals[1].ty, hir::Type::Parameter(body.hidden[0]));
    assert_eq!(body.locals[0].ty, hir::Type::Parameter(body.hidden[1]));
    assert_ne!(body.locals[0].ty, body.locals[1].ty);
    let unused = tables
        .definitions
        .iter()
        .find(|definition| definition.label == "unused")
        .unwrap();
    assert!(unused.hidden.is_empty());
}

#[test]
fn surviving_default_lookup_demands_its_generic_witness() {
    const HOST: &str = "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, pub result: T = w.op }\npub after: Integer -> Integer\n";
    const SOURCE: &str = "use host\nmake = w => host.R { w: w }\nr = make (host.W 1)\nhost.after r.result\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let (site, scheme) = typed
        .schemes
        .iter()
        .find(|(site, _)| SOURCE.get(site.0..site.1) == Some("make"))
        .unwrap();
    assert_eq!(scheme.variables.len(), 1);
    let surviving: Vec<_> = typed.default_instances.values().collect();
    assert!(
        !surviving.is_empty(),
        "public-field fixture retains its default lookup"
    );
    assert!(
        surviving
            .iter()
            .any(|value| !value.typed.selected.is_empty()),
        "default's checked operation is nonempty"
    );
    assert_eq!(typed.hidden[site], [0], "only make's actual generic parameter is needed by its retained default");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let definition = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|d| d.label == "make")
        .unwrap();
    let body = &program.bodies[program.definitions[definition].unwrap()];
    assert_eq!(body.hidden.len(), 1);
    assert!(body.locals.iter().any(|local| matches!(&local.ty, hir::Type::Meaning { arguments, .. } if arguments == &[hir::Type::Parameter(body.hidden[0])])));
}
#[test]
fn retained_private_default_expression_demands_its_generic_witness() {
    const HOST: &str = "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, result: T = w.op }\npub after: Integer -> Integer\npub read: R<a> -> a = r => r.result\n";
    const SOURCE: &str = "use host\nmake = w => host.R { w: w }\nr = make (host.W 1)\nhost.after (host.read r)\n";
    fn expressions<'a>(
        value: &'a fipe::typed::DefaultValue,
        found: &mut Vec<&'a fipe::typed::DeclaredExpression>,
    ) {
        match value {
            fipe::typed::DefaultValue::Expression(value) => found.push(value),
            fipe::typed::DefaultValue::Record { fields, .. } => {
                for (_, _, value) in fields {
                    expressions(value, found);
                }
            }
            fipe::typed::DefaultValue::Array { element, .. } => {
                expressions(element, found);
            }
            _ => (),
        }
    }
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let (site, scheme) = typed
        .schemes
        .iter()
        .find(|(site, _)| SOURCE.get(site.0..site.1) == Some("make"))
        .unwrap();
    assert_eq!(scheme.variables.len(), 1);
    let mut retained_without_lookup = Vec::new();
    for (site, bound) in &typed.bound {
        for (spot, value) in &bound.defaults {
            let mut found = Vec::new();
            expressions(value, &mut found);
            if !typed
                .default_instances
                .contains_key(&(site.0, site.1, *spot))
            {
                retained_without_lookup.extend(found);
            }
        }
    }
    for (site, value) in &typed.derived_defaults {
        let mut found = Vec::new();
        expressions(value, &mut found);
        for instance in found {
            if !typed.default_instances.values().any(|saved| {
                std::rc::Rc::ptr_eq(&saved.typed, &instance.typed)
                    && saved.value == instance.value
            }) {
                retained_without_lookup.push(instance);
            }
        }
        let _ = site;
    }
    for (site, steps) in &typed.accesses {
        for bound in steps.iter().filter_map(|step| step.bound.as_ref()) {
            for (spot, value) in &bound.defaults {
                let mut found = Vec::new();
                expressions(value, &mut found);
                if !typed
                    .default_instances
                    .contains_key(&(site.0, site.1, *spot))
                {
                    retained_without_lookup.extend(found);
                }
            }
        }
    }
    assert!(
        !retained_without_lookup.is_empty(),
        "actual executable Expression remains after temporary lookup rollback"
    );
    assert!(
        retained_without_lookup
            .iter()
            .any(|value| !value.typed.selected.is_empty()),
        "default's checked operation is nonempty"
    );
    assert_eq!(typed.hidden[site], [0], "only make's actual generic parameter is needed by its retained default");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let definition = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|d| d.label == "make")
        .unwrap();
    let body = &program.bodies[program.definitions[definition].unwrap()];
    assert_eq!(body.hidden.len(), 1);
    assert!(body.locals.iter().any(|local| matches!(&local.ty, hir::Type::Meaning { arguments, .. } if arguments == &[hir::Type::Parameter(body.hidden[0])])));
}

#[test]
fn annotated_default_lookup_keeps_caller_binder_correspondence() {
    const HOST: &str = "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, pub result: T = w.op }\npub after: Integer -> Integer\n";
    const SOURCE: &str = "use host\nmake: host.W<a> -> host.R<a> = w => host.R { w: w }\nr = make (host.W 1)\nhost.after r.result\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let (site, scheme) = typed
        .schemes
        .iter()
        .find(|(site, _)| SOURCE.get(site.0..site.1) == Some("make"))
        .unwrap();
    assert_eq!(scheme.variables.len(), 1);
    let surviving: Vec<_> = typed.default_instances.values().collect();
    assert!(
        !surviving.is_empty(),
        "public-field fixture retains its default lookup"
    );
    assert!(
        surviving
            .iter()
            .any(|value| !value.typed.selected.is_empty()),
        "default's checked operation is nonempty"
    );
    assert_eq!(typed.hidden[site], [0], "only make's actual generic parameter is needed by its retained default");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let definition = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|d| d.label == "make")
        .unwrap();
    let body = &program.bodies[program.definitions[definition].unwrap()];
    assert_eq!(body.hidden.len(), 1);
    assert!(body.locals.iter().any(|local| matches!(&local.ty, hir::Type::Meaning { arguments, .. } if arguments == &[hir::Type::Parameter(body.hidden[0])])));
}
