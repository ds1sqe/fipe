//! Guard growth, copy costs and alias preservation on retrieval.
use super::*;

const GUARD_GROWTH_METHODS: &str = "step = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\npub type Sorted<T: Ord>: Vec<T> where is_sorted self\npub type M<T: Ord> { pub token: T }\nimpl M { op: (Sorted<T> -> Integer) -> (self: Self) -> Integer }\n";
const GUARD_GROWTH_HOST: &str = "pub recall: () -> a\n";
const GUARD_GROWTH_MAIN: &str = "use host\nuse methods\nget = m => m.op\nrelay = get (methods.M 7)\nmake: Integer -> Vec<Integer> -> Integer = seed => {\n c0 = seed + 0\n c1 = seed + 1\n c2 = seed + 2\n c3 = seed + 3\n c4 = seed + 4\n c5 = seed + 5\n c6 = seed + 6\n c7 = seed + 7\n c8 = seed + 8\n c9 = seed + 9\n c10 = seed + 10\n c11 = seed + 11\n c12 = seed + 12\n c13 = seed + 13\n c14 = seed + 14\n c15 = seed + 15\n c16 = seed + 16\n c17 = seed + 17\n c18 = seed + 18\n c19 = seed + 19\n c20 = seed + 20\n c21 = seed + 21\n c22 = seed + 22\n c23 = seed + 23\n c24 = seed + 24\n c25 = seed + 25\n c26 = seed + 26\n c27 = seed + 27\n c28 = seed + 28\n c29 = seed + 29\n c30 = seed + 30\n c31 = seed + 31\n c32 = seed + 32\n c33 = seed + 33\n c34 = seed + 34\n c35 = seed + 35\n c36 = seed + 36\n c37 = seed + 37\n c38 = seed + 38\n c39 = seed + 39\n c40 = seed + 40\n c41 = seed + 41\n c42 = seed + 42\n c43 = seed + 43\n c44 = seed + 44\n c45 = seed + 45\n c46 = seed + 46\n c47 = seed + 47\n c48 = seed + 48\n c49 = seed + 49\n c50 = seed + 50\n c51 = seed + 51\n c52 = seed + 52\n c53 = seed + 53\n c54 = seed + 54\n c55 = seed + 55\n c56 = seed + 56\n c57 = seed + 57\n c58 = seed + 58\n c59 = seed + 59\n c60 = seed + 60\n c61 = seed + 61\n c62 = seed + 62\n c63 = seed + 63\n xs => c0 + c1 + c2 + c3 + c4 + c5 + c6 + c7 + c8 + c9 + c10 + c11 + c12 + c13 + c14 + c15 + c16 + c17 + c18 + c19 + c20 + c21 + c22 + c23 + c24 + c25 + c26 + c27 + c28 + c29 + c30 + c31 + c32 + c33 + c34 + c35 + c36 + c37 + c38 + c39 + c40 + c41 + c42 + c43 + c44 + c45 + c46 + c47 + c48 + c49 + c50 + c51 + c52 + c53 + c54 + c55 + c56 + c57 + c58 + c59 + c60 + c61 + c62 + c63\n}\nplain: Vec<Integer> -> Integer = make 7\nround1 = relay plain\nfn1: Vec<Integer> -> Integer = host.recall ()\nround2 = relay fn1\nfn2: Vec<Integer> -> Integer = host.recall ()\nround3 = relay fn2\nfn3: Vec<Integer> -> Integer = host.recall ()\nround4 = relay fn3\nfn4: Vec<Integer> -> Integer = host.recall ()\nround5 = relay fn4\nfn5: Vec<Integer> -> Integer = host.recall ()\nround6 = relay fn5\nfn6: Vec<Integer> -> Integer = host.recall ()\nround7 = relay fn6\nfn7: Vec<Integer> -> Integer = host.recall ()\nround8 = relay fn7\nfn8: Vec<Integer> -> Integer = host.recall ()\nround9 = relay fn8\nfn9: Vec<Integer> -> Integer = host.recall ()\nround10 = relay fn9\nfn10: Vec<Integer> -> Integer = host.recall ()\nround11 = relay fn10\nfn11: Vec<Integer> -> Integer = host.recall ()\nround12 = relay fn11\nfn12: Vec<Integer> -> Integer = host.recall ()\nround13 = relay fn12\nfn13: Vec<Integer> -> Integer = host.recall ()\nround14 = relay fn13\nfn14: Vec<Integer> -> Integer = host.recall ()\nround15 = relay fn14\nfn15: Vec<Integer> -> Integer = host.recall ()\nround16 = relay fn15\nfn16: Vec<Integer> -> Integer = host.recall ()\nround17 = relay fn16\nfn17: Vec<Integer> -> Integer = host.recall ()\nround18 = relay fn17\nfn18: Vec<Integer> -> Integer = host.recall ()\nround19 = relay fn18\nfn19: Vec<Integer> -> Integer = host.recall ()\nround20 = relay fn19\nfn20: Vec<Integer> -> Integer = host.recall ()\nround21 = relay fn20\nfn21: Vec<Integer> -> Integer = host.recall ()\nround22 = relay fn21\nfn22: Vec<Integer> -> Integer = host.recall ()\nround23 = relay fn22\nfn23: Vec<Integer> -> Integer = host.recall ()\nround24 = relay fn23\nfn24: Vec<Integer> -> Integer = host.recall ()\nround25 = relay fn24\nfn25: Vec<Integer> -> Integer = host.recall ()\nround26 = relay fn25\nfn26: Vec<Integer> -> Integer = host.recall ()\nround27 = relay fn26\nfn27: Vec<Integer> -> Integer = host.recall ()\nround28 = relay fn27\nfn28: Vec<Integer> -> Integer = host.recall ()\nround29 = relay fn28\nfn29: Vec<Integer> -> Integer = host.recall ()\nround30 = relay fn29\nfn30: Vec<Integer> -> Integer = host.recall ()\nround31 = relay fn30\nfn31: Vec<Integer> -> Integer = host.recall ()\nround32 = relay fn31\nfn32: Vec<Integer> -> Integer = host.recall ()\nround33 = relay fn32\nfn33: Vec<Integer> -> Integer = host.recall ()\nround34 = relay fn33\nfn34: Vec<Integer> -> Integer = host.recall ()\nround35 = relay fn34\nfn35: Vec<Integer> -> Integer = host.recall ()\nround36 = relay fn35\nfn36: Vec<Integer> -> Integer = host.recall ()\nround37 = relay fn36\nfn37: Vec<Integer> -> Integer = host.recall ()\nround38 = relay fn37\nfn38: Vec<Integer> -> Integer = host.recall ()\nround39 = relay fn38\nfn39: Vec<Integer> -> Integer = host.recall ()\nround40 = relay fn39\nfn40: Vec<Integer> -> Integer = host.recall ()\nround41 = relay fn40\nfn41: Vec<Integer> -> Integer = host.recall ()\nround42 = relay fn41\nfn42: Vec<Integer> -> Integer = host.recall ()\nround43 = relay fn42\nfn43: Vec<Integer> -> Integer = host.recall ()\nround44 = relay fn43\nfn44: Vec<Integer> -> Integer = host.recall ()\nround45 = relay fn44\nfn45: Vec<Integer> -> Integer = host.recall ()\nround46 = relay fn45\nfn46: Vec<Integer> -> Integer = host.recall ()\nround47 = relay fn46\nfn47: Vec<Integer> -> Integer = host.recall ()\nround48 = relay fn47\nfn48: Vec<Integer> -> Integer = host.recall ()\nround49 = relay fn48\nfn49: Vec<Integer> -> Integer = host.recall ()\nround50 = relay fn49\nfn50: Vec<Integer> -> Integer = host.recall ()\nround51 = relay fn50\nfn51: Vec<Integer> -> Integer = host.recall ()\nround52 = relay fn51\nfn52: Vec<Integer> -> Integer = host.recall ()\nround53 = relay fn52\nfn53: Vec<Integer> -> Integer = host.recall ()\nround54 = relay fn53\nfn54: Vec<Integer> -> Integer = host.recall ()\nround55 = relay fn54\nfn55: Vec<Integer> -> Integer = host.recall ()\nround56 = relay fn55\nfn56: Vec<Integer> -> Integer = host.recall ()\nround57 = relay fn56\nfn57: Vec<Integer> -> Integer = host.recall ()\nround58 = relay fn57\nfn58: Vec<Integer> -> Integer = host.recall ()\nround59 = relay fn58\nfn59: Vec<Integer> -> Integer = host.recall ()\nround60 = relay fn59\nfn60: Vec<Integer> -> Integer = host.recall ()\nround61 = relay fn60\nfn61: Vec<Integer> -> Integer = host.recall ()\nround62 = relay fn61\nfn62: Vec<Integer> -> Integer = host.recall ()\nround63 = relay fn62\nfn63: Vec<Integer> -> Integer = host.recall ()\nround64 = relay fn63\n0\n";

struct GuardGrowthPending {
    round: usize,
    body: usize,
    block: usize,
    statement: usize,
    dest: usize,
    node: usize,
    before: u64,
    argument: std::rc::Rc<fipe::value::Closure>,
}

fn guard_growth_spans(module: &fipe::ast::Module) -> Vec<fipe::token::Span> {
    use fipe::ast::{Entry, ExprKind, PatternKind};
    let mut found = std::collections::BTreeMap::new();
    for entry in &module.entries {
        let Entry::Line(id) = entry else {
            continue;
        };
        let ExprKind::Bind { pattern, value, .. } =
            module.expr(*id).unwrap().kind
        else {
            continue;
        };
        let PatternKind::Name(name) = &module.pattern(pattern).unwrap().kind
        else {
            continue;
        };
        let Some(round) = name
            .segments
            .last()
            .and_then(|name| name.strip_prefix("round"))
            .and_then(|n| n.parse::<usize>().ok())
        else {
            continue;
        };
        let call = module.expr(value).unwrap();
        assert!(matches!(call.kind, ExprKind::Call { .. }));
        assert!(found.insert(round, call.span).is_none());
    }
    assert_eq!(
        found.keys().copied().collect::<Vec<_>>(),
        (1..=64).collect::<Vec<_>>()
    );
    found.into_values().collect()
}

fn guard_growth_test(program: &fipe::mir::Program) -> usize {
    let tables = program.tables.borrow();
    let found: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "methods"
                && GUARD_GROWTH_METHODS.get(test.span.start..test.span.end)
                    == Some("is_sorted self"))
            .then_some(index)
        })
        .collect();
    assert_eq!(found.len(), 1, "actual source-owned Sorted Test");
    assert!(program.tests[found[0]].is_some());
    found[0]
}

fn guard_growth_guard(
    guard: &fipe::value::Guard,
    test: usize,
    program: &fipe::mir::Program,
) -> (usize, usize) {
    use fipe::hir::{Predicate, Type};
    assert_eq!(guard.spot, 0);
    let tables = program.tables.borrow();
    assert!(guard.entry < tables.entries.len());
    let mut predicates = vec![&guard.predicate];
    let mut types = Vec::new();
    let (mut predicate_nodes, mut type_nodes, mut matched) = (0, 0, 0);
    while let Some(predicate) = predicates.pop() {
        predicate_nodes += 1;
        match predicate {
            Predicate::All(parts) | Predicate::Any(parts) => {
                predicates.extend(parts);
            }
            Predicate::Not(inner) => predicates.push(inner),
            Predicate::Function { parameter, result } => {
                predicates.extend([parameter.as_ref(), result.as_ref()]);
            }
            Predicate::Test { index, meanings } => {
                types.extend(meanings);
                if *index == test {
                    matched += 1;
                    let [Type::Parameter(id)] = meanings.as_slice() else {
                        panic!("actual row-owned generic Sorted witness")
                    };
                    let witnesses: Vec<_> = guard
                        .witnesses
                        .iter()
                        .filter(|(bound, _)| bound == id)
                        .collect();
                    assert_eq!(witnesses.len(), 1);
                    let Type::Meaning { index, arguments } =
                        witnesses[0].1.as_type()
                    else {
                        panic!("actual Integer witness")
                    };
                    assert!(arguments.is_empty());
                    assert_eq!(
                        tables.namespaces[tables.meanings[*index].namespace],
                        "prelude"
                    );
                    assert_eq!(tables.meanings[*index].label, "Integer");
                }
            }
            Predicate::Nonzero { .. } => (),
        }
    }
    assert_eq!(matched, 1);
    while let Some(ty) = types.pop() {
        type_nodes += 1;
        match ty {
            Type::Meaning { arguments, .. } => types.extend(arguments),
            Type::Tuple(parts)
            | Type::Packed(parts)
            | Type::All(parts)
            | Type::Sum(parts) => types.extend(parts),
            Type::Array { element, length } => {
                types.extend([element.as_ref(), length.as_ref()]);
            }
            Type::Function { parameter, result } => {
                types.extend([parameter.as_ref(), result.as_ref()]);
            }
            Type::Not(inner) => types.push(inner),
            _ => (),
        }
    }
    (predicate_nodes, type_nodes)
}

fn guard_growth_before(
    machine: &Machine,
    span: fipe::token::Span,
    round: usize,
) -> Option<GuardGrowthPending> {
    use fipe::{
        mir::{Operand, Rvalue, Statement},
        value::Value,
        vm::Frame,
    };
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return None;
    };
    let program = machine.program().unwrap();
    let block = &program.bodies[frame.body].blocks[frame.block];
    let Some(Statement::Assign(dest, Rvalue::Admit { values, .. })) =
        block.statements.get(frame.statement)
    else {
        return None;
    };
    let node = block.nodes[frame.statement];
    let tables = program.tables.borrow();
    if tables.namespaces[tables.nodes[node].namespace] != "main"
        || tables.nodes[node].span != span
    {
        return None;
    }
    let Operand::Local(argument) = values[1] else {
        panic!("actual source supply in its local")
    };
    let Value::Function(function) = &frame.locals[argument] else {
        panic!("real checked function argument")
    };
    assert!(function.filled.is_empty());
    assert!(
        function.meanings.is_empty(),
        "no ordinary hidden type-copy fee may mask guard-vector cost"
    );
    assert_eq!(
        function.captures.len(),
        64,
        "actual factory captures, not guessed source depth"
    );
    assert!(function
        .captures
        .iter()
        .all(|value| matches!(value, Value::Int(_))));
    let lambda = &tables.nodes[program.bodies[function.body].node];
    assert_eq!(tables.namespaces[lambda.namespace], "main");
    assert!(GUARD_GROWTH_MAIN
        .get(lambda.span.start..lambda.span.end)
        .unwrap()
        .starts_with("xs => c0 + c1"));
    assert_eq!(program.bodies[function.body].arity, 1);
    Some(GuardGrowthPending {
        round,
        body: frame.body,
        block: frame.block,
        statement: frame.statement,
        dest: *dest,
        node,
        before: machine.charged(),
        argument: function.clone(),
    })
}

fn guard_growth_after(
    machine: &Machine,
    pending: &GuardGrowthPending,
    value: &fipe::value::Value,
    aliases: &[std::rc::Rc<fipe::value::Closure>],
    test: usize,
) -> std::rc::Rc<fipe::value::Closure> {
    use fipe::{value::Value, vm::Frame};
    use std::rc::Rc;
    let Value::Tuple(parts) = value else {
        panic!("actual admission result tuple")
    };
    let [Value::Function(_), Value::Function(function)] = parts.as_slice()
    else {
        panic!("private callee and guarded argument")
    };
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        panic!("assignment completion in caller")
    };
    assert_eq!((frame.body, frame.block), (pending.body, pending.block));
    assert_eq!(frame.statement, pending.statement + 1);
    let Value::Tuple(stored) = &frame.locals[pending.dest] else {
        panic!("same destination tuple")
    };
    assert!(Rc::ptr_eq(parts, stored));
    assert!(!Rc::ptr_eq(function, &pending.argument));
    assert_eq!(function.body, pending.argument.body);
    assert_eq!(function.captures, pending.argument.captures);
    assert_eq!(function.filled, pending.argument.filled);
    assert_eq!(function.guards.len(), pending.round);
    for (old, copied) in pending.argument.guards.iter().zip(&function.guards) {
        assert!(!std::ptr::eq(old, copied), "distinct actual guard objects");
        assert_eq!(
            (old.spot, old.entry, &old.predicate),
            (copied.spot, copied.entry, &copied.predicate)
        );
        assert!(Rc::ptr_eq(&old.witnesses, &copied.witnesses));
    }
    let program = machine.program().unwrap();
    let mut nodes = (0, 0);
    for guard in &function.guards {
        let shape = guard_growth_guard(guard, test, program);
        nodes.0 += shape.0;
        nodes.1 += shape.1;
    }
    for (count, alias) in aliases.iter().enumerate() {
        assert_eq!(alias.guards.len(), count, "old aliases never gain guards");
        for guard in &alias.guards {
            guard_growth_guard(guard, test, program);
        }
    }
    println!("GUARD_GROWTH round={} before={} after={} delta={} captures={} guards={} predicate_nodes={} type_nodes={}",
        pending.round, pending.before, machine.charged(), machine.charged().checked_sub(pending.before).unwrap(),
        function.captures.len(), function.guards.len(), nodes.0, nodes.1);
    function.clone()
}

fn guard_growth_operation(
    tables: &fipe::hir::Tables,
    declaration: &fipe::hir::Declaration,
    arguments: &[super::Value],
    published: &mut Option<std::rc::Rc<fipe::value::Closure>>,
    operations: &mut usize,
) -> super::Value {
    use fipe::value::Value;
    use std::rc::Rc;
    assert_eq!(declaration.label, "op");
    let [Value::Function(function), Value::Record(receiver)] = arguments else {
        panic!("actual self-last op arguments")
    };
    assert_eq!(receiver.fields, [Value::Int(7)]);
    assert_eq!(
        tables.namespaces[tables.meanings[receiver.meaning].namespace],
        "methods"
    );
    assert_eq!(tables.meanings[receiver.meaning].label, "M");
    assert!(
        Rc::ptr_eq(
            function,
            &published.take().expect("published admission precedes op")
        ),
        "Host freezing must preserve actual published Rc or expose first loss"
    );
    *operations += 1;
    assert_eq!(function.guards.len(), *operations);
    Value::Int(7)
}

#[test]
fn public_retrieval_guard_growth_preserves_old_aliases_and_observes_copy_work()
{
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::Stop,
    };
    use std::rc::Rc;
    let mut declarations = Declarations::new();
    declarations.module("host", GUARD_GROWTH_HOST).unwrap();
    declarations
        .module("methods", GUARD_GROWTH_METHODS)
        .unwrap();
    let module = parse(lex(GUARD_GROWTH_MAIN)).unwrap();
    let spans = guard_growth_spans(&module);
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("public bounded round-trip producer");
    let program = check::program(&unit);
    let mut machine = Machine::new(None);
    machine.begin(&program);
    let test = guard_growth_test(machine.program().unwrap());
    let mut aliases = Vec::new();
    let mut pending: Option<GuardGrowthPending> = None;
    let mut published = None;
    let (mut operations, mut recalls) = (0, 0);
    for _ in 0..100_000 {
        match machine.next_stop() {
            Stop::Before(_) => {
                if operations < 64 && pending.is_none() {
                    if let Some(observed) = guard_growth_before(
                        &machine,
                        spans[operations],
                        operations + 1,
                    ) {
                        assert_eq!(observed.argument.guards.len(), operations);
                        if operations == 0 {
                            aliases.push(observed.argument.clone());
                        } else {
                            assert!(Rc::ptr_eq(
                                &observed.argument,
                                &aliases[operations]
                            ));
                        }
                        pending = Some(observed);
                    }
                }
            }
            Stop::After(node, value) => {
                if pending.as_ref().is_some_and(|pending| pending.node == node)
                    && matches!(value, Value::Tuple(_))
                {
                    let completed = pending.take().unwrap();
                    let guarded = guard_growth_after(
                        &machine, &completed, &value, &aliases, test,
                    );
                    aliases.push(guarded.clone());
                    assert!(published.replace(guarded).is_none());
                }
            }
            Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let tables = machine.program().unwrap().tables.borrow();
                let declaration = &tables.declarations[declaration];
                let namespace = &tables.namespaces[declaration.namespace];
                let reply = if namespace == "methods" {
                    guard_growth_operation(
                        &tables,
                        declaration,
                        &arguments,
                        &mut published,
                        &mut operations,
                    )
                } else {
                    assert_eq!(namespace, "host");
                    assert_eq!(declaration.label, "recall");
                    assert_eq!(arguments, [Value::Unit]);
                    recalls += 1;
                    assert_eq!(recalls, operations);
                    Value::Function(aliases[operations].clone())
                };
                drop(tables);
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Request(other) => panic!("typed callback only: {other:?}"),
            Stop::Done(result) => {
                assert_eq!(result.unwrap(), Value::Int(0));
                assert_eq!((operations, recalls, aliases.len()), (64, 63, 65));
                assert!(pending.is_none() && published.is_none());
                println!(
                    "GUARD_GROWTH_END rounds=64 aliases=65 charged={}",
                    machine.charged()
                );
                return;
            }
        }
    }
    panic!("bounded64-round producer must finish");
}
