//! Creator associations for guards on owned signed functions.
use super::*;

const OWNED_GUARD_HOST: &str =
    "pub items: a -> Vec<a>\npub after: () -> Integer\n";
const OWNED_GUARD_INTEGER: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\napply = f x => f x\ninvoke: Ord a => a -> (Sorted<a> -> Integer) -> Integer = seed fn => apply fn (host.items seed)\npass = value consumer => consumer value\ngo = seed => {\n callback = invoke seed\n forward = fn => fn (xs => host.after ())\n pass callback forward\n}\ngo 7\n";
const OWNED_GUARD_STRING: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\napply = f x => f x\ninvoke: Ord a => a -> (Sorted<a> -> Integer) -> Integer = seed fn => apply fn (host.items seed)\npass = value consumer => consumer value\ngo = seed => {\n callback = invoke seed\n forward = fn => fn (xs => host.after ())\n pass callback forward\n}\ngo \"tag\"\n";

#[derive(Default, Debug)]
struct OwnedGuardAttachments {
    outer: bool,
    inner: bool,
    original_callback_alias: bool,
}

#[derive(Default, Debug)]
struct OwnedGuardExecution {
    tested: bool,
    lambda_entered: bool,
}

#[derive(Default, Debug)]
struct OwnedGuardObservation {
    attachments: OwnedGuardAttachments,
    execution: OwnedGuardExecution,
    errors: Vec<String>,
    creator_ids: Vec<(usize, usize)>,
    origin: Option<usize>,
    outer_guard: Option<fipe::value::Guard>,
    original_inner: Option<std::rc::Rc<fipe::value::Closure>>,
}

fn owned_guard_creator_associations(
    tables: &fipe::hir::Tables,
    guard: &fipe::value::Guard,
    demanded: &[usize],
    meaning: &str,
    observed: &mut OwnedGuardObservation,
) -> bool {
    use fipe::hir::Type;
    let mut valid = true;
    for &id in demanded {
        let matches: Vec<_> = guard
            .witnesses
            .iter()
            .filter(|(captured, _)| *captured == id)
            .collect();
        if matches.len() != 1 {
            observed.errors.push(format!(
                "creator ID{id} requires one association, got {}",
                matches.len()
            ));
            valid = false;
            continue;
        }
        let Type::Meaning { index, arguments } = matches[0].1.as_type() else {
            observed.errors.push(format!(
                "actual association ID{id} is not nominal: {:?}",
                matches[0].1.as_type()
            ));
            valid = false;
            continue;
        };
        if !arguments.is_empty()
            || tables.namespaces[tables.meanings[*index].namespace] != "prelude"
            || tables.meanings[*index].label != meaning
        {
            observed.errors.push(format!(
                "association ID{id} expected {meaning}, got {:?}",
                matches[0].1.as_type()
            ));
            valid = false;
        }
        let creator: Vec<_> = observed
            .creator_ids
            .iter()
            .filter_map(|(known, body)| (*known == id).then_some(*body))
            .collect();
        if creator.is_empty() {
            observed.errors.push(format!("association ID{id} has no earlier actual creator hidden/meaning snapshot"));
            valid = false;
        }
        println!("OWNED_GUARD_CREATOR id={id} creator_bodies={creator:?} meaning={:?}", matches[0].1.as_type());
    }
    valid
}

fn owned_guard_association(
    machine: &Machine,
    function: &fipe::value::Closure,
    test: usize,
    meaning: &str,
    leading_function: bool,
    observed: &mut OwnedGuardObservation,
) -> bool {
    use fipe::hir::{Predicate, Type};
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let guards: Vec<_> = function
        .guards
        .iter()
        .filter(|guard| {
            Some(guard.entry) == observed.origin
                && bound_order_test_ids(&guard.predicate).contains(&test)
        })
        .collect();
    println!("OWNED_GUARD_ASSOC body={} expected_leading_function={leading_function} guards={:?}", function.body, function.guards);
    if guards.is_empty() {
        observed.errors.push(format!("missing semantic guard body={} leading_function={leading_function}", function.body));
        return false;
    }
    let mut valid = true;
    for guard in guards {
        if matches!(guard.predicate, Predicate::Function { .. })
            != leading_function
        {
            observed.errors.push(format!("guard leading Function shape must match expected binding level: {:?}", guard.predicate));
            valid = false;
        }
        let mut pending = vec![&guard.predicate];
        let mut demanded = Vec::new();
        while let Some(predicate) = pending.pop() {
            match predicate {
                Predicate::All(parts) | Predicate::Any(parts) => {
                    pending.extend(parts);
                }
                Predicate::Not(inner) => pending.push(inner),
                Predicate::Function { parameter, result } => {
                    pending.push(result);
                    pending.push(parameter);
                }
                Predicate::Test { index, meanings } if *index == test => {
                    for actual in meanings {
                        if let Type::Parameter(id) = actual {
                            demanded.push(*id);
                        } else {
                            observed.errors.push(format!("creator template must retain actual Parameter identity, got {actual:?}"));
                            valid = false;
                        }
                    }
                }
                Predicate::Test { .. } | Predicate::Nonzero { .. } => {}
            }
        }
        if demanded.is_empty() {
            observed.errors.push(
                "generic semantic guard has no demanded parameter IDs".into(),
            );
            valid = false;
        }
        valid &= owned_guard_creator_associations(
            &tables, guard, &demanded, meaning, observed,
        );
    }
    valid
}

fn observe_owned_test(
    machine: &Machine,
    frame: &fipe::vm::BodyFrame,
    test: Option<usize>,
    test_body: Option<usize>,
    meaning: &str,
    observed: &mut OwnedGuardObservation,
) -> bool {
    let joined = machine.program().unwrap();
    let body = &joined.bodies[frame.body];
    if Some(frame.body) == test_body {
        let Some(test) = test else { return false };
        let tables = joined.tables.borrow();
        let ids = &tables.tests[test].parameters;
        if ids.is_empty() {
            observed
                .errors
                .push("generic source Test must declare a parameter".into());
        }
        for id in ids {
            let actual = body
                .hidden
                .iter()
                .position(|parameter| parameter == id)
                .and_then(|position| frame.meanings.get(position));
            match actual {
                Some(fipe::hir::Type::Meaning { index, arguments }) if arguments.is_empty() && tables.namespaces[tables.meanings[*index].namespace] == "prelude" && tables.meanings[*index].label == meaning => (),
                _ => observed.errors.push(format!("actual Test parameter ID{id} expected {meaning}, got {actual:?}")),
            }
        }
        observed.execution.tested = true;
    }
    true
}

fn observe_owned_lambda(
    machine: &Machine,
    frame: &fipe::vm::BodyFrame,
    source: &str,
    observed: &mut OwnedGuardObservation,
) {
    use fipe::mir::{Callee, Terminator};
    let joined = machine.program().unwrap();
    let body = &joined.bodies[frame.body];
    {
        let tables = joined.tables.borrow();
        if body.blocks.iter().any(|block| {
            let Terminator::Call {
                callee: Callee::Host(declaration),
                ..
            } = &block.terminator
            else {
                return false;
            };
            let declaration = &tables.declarations[*declaration];
            let Some(node) =
                block.nodes.last().map(|node| &tables.nodes[*node])
            else {
                return false;
            };
            tables.namespaces[declaration.namespace] == "host"
                && declaration.label == "after"
                && tables.namespaces[node.namespace] == "main"
                && source.get(node.span.start..node.span.end)
                    == Some("host.after ()")
        }) {
            observed.execution.lambda_entered = true;
        }
    }
}

fn observe_owned_outer(
    machine: &Machine,
    frame: &fipe::vm::BodyFrame,
    function: &std::rc::Rc<fipe::value::Closure>,
    args: &[fipe::mir::Operand],
    test: usize,
    valid: bool,
    observed: &mut OwnedGuardObservation,
) {
    use fipe::{value::Value, vm::Frame};
    observed.attachments.outer |= valid;
    observed.outer_guard = function
        .guards
        .iter()
        .find(|guard| {
            Some(guard.entry) == observed.origin
                && bound_order_test_ids(&guard.predicate).contains(&test)
        })
        .cloned();
    if args.len() == 1 {
        if let Some(Value::Function(original)) =
            owned_guard_operand(machine, frame, args[0])
        {
            println!(
                "OWNED_GUARD_ORIGINAL_INNER body={} guards={:?}",
                original.body, original.guards
            );
            if !original.guards.is_empty() {
                observed.errors.push(
                    "unsigned inner lambda must start without guards".into(),
                );
            }
            observed.original_inner = Some(original);
        }
    }
    for prior in machine.frames() {
        if let Frame::Body(prior) = prior {
            for value in &prior.locals {
                if let Value::Function(alias) = value {
                    if alias.body == function.body
                        && alias.guards.is_empty()
                        && !std::rc::Rc::ptr_eq(alias, function)
                    {
                        observed.attachments.original_callback_alias = true;
                    }
                }
            }
        }
    }
}

fn observe_owned_inner(
    function: &std::rc::Rc<fipe::value::Closure>,
    test: usize,
    valid: bool,
    observed: &mut OwnedGuardObservation,
) {
    let same_entry = function.guards.iter().find(|guard| {
        Some(guard.entry) == observed.origin
            && bound_order_test_ids(&guard.predicate).contains(&test)
    });
    let same_witnesses = same_entry
        .zip(observed.outer_guard.as_ref())
        .is_some_and(|(inner, outer)| {
            std::rc::Rc::ptr_eq(&inner.witnesses, &outer.witnesses)
        });
    let private_alias =
        observed.original_inner.as_ref().is_some_and(|original| {
            original.body == function.body
                && original.guards.is_empty()
                && !std::rc::Rc::ptr_eq(original, function)
        });
    observed.attachments.inner |= valid && same_witnesses && private_alias;
    if !same_witnesses {
        observed.errors.push(
            "derived Sorted guard must retain exact outer-entry witness Rc"
                .into(),
        );
    }
    if !private_alias {
        observed.errors.push("derived inner function must be private samebody copy of original unsigned lambda".into());
    }
}

fn observe_owned_guard(
    machine: &Machine,
    source: &str,
    test: Option<usize>,
    test_body: Option<usize>,
    meaning: &str,
    observed: &mut OwnedGuardObservation,
) {
    use fipe::{
        mir::{Callee, Terminator},
        value::Value,
        vm::Frame,
    };
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return;
    };
    let joined = machine.program().unwrap();
    let body = &joined.bodies[frame.body];
    if !observe_owned_test(machine, frame, test, test_body, meaning, observed) {
        return;
    }
    observe_owned_lambda(machine, frame, source, observed);
    let block = &body.blocks[frame.block];
    if frame.statement != block.statements.len() {
        return;
    }
    let Terminator::Call {
        callee: Callee::Value(operand),
        args,
        ..
    } = &block.terminator
    else {
        return;
    };
    let Some(node) = block.nodes.last() else {
        return;
    };
    let expression_source = {
        let tables = joined.tables.borrow();
        let node = &tables.nodes[*node];
        if tables.namespaces[node.namespace] != "main" {
            return;
        }
        source.get(node.span.start..node.span.end).unwrap_or("")
    };
    let outer = match expression_source {
        "fn (xs => host.after ())" => true,
        "f x" => false,
        _ => return,
    };
    println!("OWNED_GUARD_VALUE_CALL text={expression_source:?} frame={} operand={operand:?} args={args:?}", frame.body);
    let Some(Value::Function(function)) =
        owned_guard_operand(machine, frame, *operand)
    else {
        observed.errors.push(format!(
            "actual {expression_source} operand is not a Function"
        ));
        return;
    };
    let Some(test) = test else {
        observed
            .errors
            .push("actual source Test catalog missing at attachment".into());
        return;
    };
    let valid = args.len() == 1
        && owned_guard_association(
            machine, &function, test, meaning, outer, observed,
        );
    if outer {
        observe_owned_outer(
            machine, frame, &function, args, test, valid, observed,
        );
    } else {
        observe_owned_inner(&function, test, valid, observed);
    }
}

fn snapshot_owned_creators(
    machine: &Machine,
    meaning: &str,
    observed: &mut OwnedGuardObservation,
) {
    use fipe::{hir::Type, vm::Frame};
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    for frame in machine.frames() {
        let Frame::Body(frame) = frame else { continue };
        for (id, actual) in
            joined.bodies[frame.body].hidden.iter().zip(&frame.meanings)
        {
            let Type::Meaning { index, arguments } = actual else {
                continue;
            };
            if arguments.is_empty()
                && tables.namespaces[tables.meanings[*index].namespace]
                    == "prelude"
                && tables.meanings[*index].label == meaning
                && !observed.creator_ids.contains(&(*id, frame.body))
            {
                println!("OWNED_GUARD_CREATOR_SNAPSHOT id={id} body={} meaning={actual:?}", frame.body);
                observed.creator_ids.push((*id, frame.body));
            }
        }
    }
}

fn owned_binder_diagnostic(
    module: &fipe::ast::Module,
    typed: &fipe::typed::Typed,
    source: &str,
    argument: Option<fipe::ast::ExprId>,
    argument_span: fipe::token::Span,
) -> fipe::token::Span {
    for entry in &module.entries {
        let fipe::ast::Entry::Line(id) = entry else {
            continue;
        };
        let Some(expression) = module.expr(*id) else {
            continue;
        };
        let fipe::ast::ExprKind::Bind { pattern, value, .. } = &expression.kind
        else {
            continue;
        };
        let pattern_node = module.pattern(*pattern).unwrap();
        let fipe::ast::PatternKind::Name(name) = &pattern_node.kind else {
            continue;
        };
        if name.segments.last().map(String::as_str) != Some("invoke") {
            continue;
        }
        println!("OWNED_DIAG_INVOKE binding={id:?} site={:?} scheme={:?} body_parameters={:?} body_type={:?}", pattern_node.span, typed.binding(*id), typed.body_parameters.get(&(pattern_node.span.start, pattern_node.span.end)), typed.expr(*value));
        if let Some(fipe::ast::Expr {
            kind: fipe::ast::ExprKind::Arms(arms),
            ..
        }) = module.expr(*value)
        {
            for arm in arms {
                for parameter in &arm.patterns {
                    let pattern = module.pattern(*parameter).unwrap();
                    println!("OWNED_DIAG_PARAM source={:?} pattern={parameter:?} site={:?} body_type={:?}", source.get(pattern.span.start..pattern.span.end), pattern.span, typed.pattern(*parameter));
                }
            }
        }
    }
    let fn_start =
        source.find("apply fn (host.items seed)").unwrap() + "apply ".len();
    let fn_span = fipe::token::Span {
        start: fn_start,
        end: fn_start + "fn".len(),
    };
    let fn_expression = match module.at(fn_start) {
        Some(fipe::ast::Node::Expr(id)) => Some(id),
        _ => None,
    };
    println!("OWNED_DIAG_FN_REF expression={fn_expression:?} span={fn_span:?} known={:?}", fn_expression.and_then(|id| typed.known(id)));
    for check in &typed.checks {
        if check.place == fn_span
            || check.place == argument_span
            || check.value.is_some_and(|id| {
                Some(id) == argument || Some(id) == fn_expression
            })
        {
            println!("OWNED_DIAG_RELEVANT_CHECK value={:?} place={:?} receiving_call={:?} target={:?} full={check:?}", check.value, check.place, check.receiving_call, check.target);
        }
    }
    fn_span
}

fn owned_ir_binder_diagnostic(
    program: &fipe::mir::Program,
    fn_span: fipe::token::Span,
    argument_span: fipe::token::Span,
) {
    let tables = program.tables.borrow();
    for (index, node) in tables.nodes.iter().enumerate() {
        if tables.namespaces[node.namespace] == "main"
            && (node.span == fn_span || node.span == argument_span)
        {
            println!(
                "OWNED_DIAG_IR_NODE index={index} span={:?} ty={:?} kind={:?}",
                node.span, node.ty, node.kind
            );
        }
    }
    for (index, entry) in tables.entries.iter().enumerate() {
        if tables.namespaces[entry.namespace] == "main"
            && (entry.span == fn_span || entry.span == argument_span)
        {
            println!(
                "OWNED_DIAG_IR_ENTRY index={index} span={:?} predicate={:?}",
                entry.span, entry.predicate
            );
        }
    }
    for (index, definition) in tables.definitions.iter().enumerate() {
        if tables.namespaces[definition.namespace] == "main"
            && definition.label == "invoke"
        {
            println!("OWNED_DIAG_INVOKE_IR definition={index} parameters={:?} hidden={:?} ty={:?} actual_body={:?}", definition.parameters, definition.hidden, definition.ty, program.definitions[index]);
            if let Some(body) = program.definitions[index] {
                println!("OWNED_DIAG_INVOKE_BODY index={body} hidden={:?} locals={:?}", program.bodies[body].hidden, program.bodies[body].locals);
            }
        }
    }
}

fn owned_guard_producer(
    source: &str,
) -> (fipe::mir::Program, bool, fipe::token::Span) {
    let mut declarations = Declarations::new();
    declarations.module("host", OWNED_GUARD_HOST).unwrap();
    let module = parse(lex(source)).expect("signed public source syntax");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("signed public producer resolution");
    let typed = fipe::infer::infer(&module, &resolved, &declarations, &[])
        .expect("signed public producer inference");
    let call_start = source.find("pass callback forward").unwrap();
    let call_span = fipe::token::Span {
        start: call_start,
        end: call_start + "pass callback forward".len(),
    };
    let argument_span = fipe::token::Span {
        start: call_start + "pass ".len(),
        end: call_start + "pass callback".len(),
    };
    let argument = match module.at(argument_span.start) {
        Some(fipe::ast::Node::Expr(id))
            if module
                .expr(id)
                .is_some_and(|expr| expr.span == argument_span) =>
        {
            Some(id)
        }
        _ => None,
    };
    let matching_checks: Vec<_> = typed
        .checks
        .iter()
        .filter(|check| {
            check.value == argument
                && argument.is_some()
                && check.place == argument_span
        })
        .collect();
    println!("OWNED_GUARD_TYPED_ORIGIN argument={argument:?} argument_span={argument_span:?} call={call_span:?} checks={matching_checks:?}");
    let typed_origin = matching_checks.iter().any(|check| matches!(&check.target, Some(fipe::types::Type::Function { parameter, .. }) if matches!(parameter.as_ref(), fipe::types::Type::Function { .. })));
    let fn_span = owned_binder_diagnostic(
        &module,
        &typed,
        source,
        argument,
        argument_span,
    );
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("signed public producer admission");
    let program = check::program(&unit);
    owned_ir_binder_diagnostic(&program, fn_span, argument_span);
    (program, typed_origin, argument_span)
}

fn owned_guard_catalog(
    machine: &Machine,
    source: &str,
    observed: &mut OwnedGuardObservation,
) -> (Option<usize>, Option<usize>) {
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        let tests: Vec<_> = tables
            .tests
            .iter()
            .enumerate()
            .filter_map(|(index, test)| {
                (tables.namespaces[test.namespace] == "main"
                    && source.get(test.span.start..test.span.end)
                        == Some("is_sorted self"))
                .then_some(index)
            })
            .collect();
        let test = (tests.len() == 1).then(|| tests[0]);
        let body =
            test.and_then(|test| joined.tests.get(test).copied().flatten());
        println!("OWNED_GUARD_CATALOG tests={tests:?} selected={test:?} compiled_body={body:?}");
        if test.is_none() {
            observed.errors.push(format!(
                "require one semantic source Test, got {tests:?}"
            ));
        }
        if body.is_none() {
            observed.errors.push(
                "actual semantic Test body absent before execution".into(),
            );
        }
        (test, body)
    }
}

fn owned_guard_origin(
    machine: &Machine,
    argument_span: fipe::token::Span,
    test: Option<usize>,
    typed_origin: bool,
    observed: &mut OwnedGuardObservation,
) {
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        let entries: std::collections::BTreeSet<_> = tables.nodes.iter().filter_map(|node| {
            let fipe::hir::Kind::Enter { entry, value } = &node.kind else { return None };
            let value = &tables.nodes[*value];
            let nested = matches!(&tables.entries[*entry].predicate, fipe::hir::Predicate::Function { parameter, .. } if matches!(parameter.as_ref(), fipe::hir::Predicate::Function { .. }));
            (tables.namespaces[value.namespace] == "main" && value.span == argument_span && nested
                && test.is_some_and(|test| bound_order_test_ids(&tables.entries[*entry].predicate).contains(&test))).then_some(*entry)
        }).collect::<std::collections::BTreeSet<_>>();
        println!("OWNED_GUARD_IR_ORIGIN typed_origin={typed_origin} entries={entries:?}");
        if entries.len() == 1 {
            observed.origin = entries.iter().copied().next();
        } else {
            observed.errors.push(format!("require one actual nested Function entry at pass callback argument, got {entries:?}"));
        }
        if !typed_origin {
            observed.errors.push("missing typed Check target/receiving-call at pass callback argument".into());
        }
    }
}

fn assert_owned_guard_result(
    machine: &Machine,
    sorted: bool,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
    test: Option<usize>,
    typed_origin: bool,
    observed: &OwnedGuardObservation,
) {
    use fipe::value::Value;
    if sorted {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert_eq!(calls, ["items", "after"]);
        assert!(
            observed.execution.lambda_entered,
            "healthy actual lambda must execute"
        );
    } else {
        let fault = result.unwrap_err();
        let Reason::Failed { entry, .. } = fault.reason else {
            panic!("actual Sorted refusal: {fault:?}")
        };
        assert_eq!(Some(entry), observed.origin, "negative must fail at original pass-bound Function entry, not independent apply check");
        assert!(
            test.is_some_and(|test| bound_order_test_ids(
                &machine.program().unwrap().tables.borrow().entries[entry]
                    .predicate
            )
            .contains(&test)),
            "same source Test owns negative entry"
        );
        assert_eq!(calls, ["items"]);
        assert!(
            !observed.execution.lambda_entered,
            "negative check precedes original lambda body"
        );
    }
    assert!(
        typed_origin && observed.origin.is_some(),
        "source-owned first entry must be real: {observed:?}"
    );
    assert!(
        observed.attachments.outer && observed.attachments.inner,
        "both actual attachment levels required: {observed:?}"
    );
    assert!(
        observed.execution.tested,
        "actual semantic Test must execute: {observed:?}"
    );
    assert!(
        observed.errors.is_empty(),
        "actual producer/capture identity errors: {observed:?}"
    );
    assert!(
        observed
            .original_inner
            .as_ref()
            .is_some_and(|original| original.guards.is_empty()),
        "actual retained unsigned lambda alias must remain unchanged"
    );
    // The outer callback original alias remains separately reported.
}

fn owned_guard_case(meaning: &str, sorted: bool) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::Stop,
    };
    let source = if meaning == "Integer" {
        OWNED_GUARD_INTEGER
    } else {
        OWNED_GUARD_STRING
    };
    let (program, typed_origin, argument_span) = owned_guard_producer(source);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let mut observed = OwnedGuardObservation::default();
    let (test, test_body) =
        owned_guard_catalog(&machine, source, &mut observed);
    owned_guard_origin(
        &machine,
        argument_span,
        test,
        typed_origin,
        &mut observed,
    );
    let mut calls = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if matches!(stop, Stop::Before(_)) {
            snapshot_owned_creators(&machine, meaning, &mut observed);
            observe_owned_guard(
                &machine,
                source,
                test,
                test_body,
                meaning,
                &mut observed,
            );
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => (),
            Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let joined = machine.program().unwrap();
                let tables = joined.tables.borrow();
                let declaration = &tables.declarations[declaration];
                assert_eq!(tables.namespaces[declaration.namespace], "host");
                let label = declaration.label.clone();
                let reply = match label.as_str() {
                    "items" => {
                        let mut items = if meaning == "Integer" {
                            assert_eq!(arguments, [Value::Int(7)]);
                            vec![Value::Int(1), Value::Int(2)]
                        } else {
                            assert_eq!(arguments, [Value::text("tag")]);
                            vec![Value::text("a"), Value::text("b")]
                        };
                        if !sorted {
                            items.reverse();
                        }
                        Value::seq(items)
                    }
                    "after" => {
                        assert_eq!(arguments, [Value::Unit]);
                        Value::Int(7)
                    }
                    _ => panic!("unexpected recursive request {label}"),
                };
                calls.push(label);
                drop(tables);
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Request(other) => {
                panic!("unexpected recursive request {other:?}")
            }
            Stop::Done(result) => {
                println!("OWNED_GUARD_TERMINAL meaning={meaning} sorted={sorted} result={result:?} calls={calls:?} observed={observed:?}");
                assert_owned_guard_result(
                    &machine,
                    sorted,
                    result,
                    &calls,
                    test,
                    typed_origin,
                    &observed,
                );
                return;
            }
        }
    }
    panic!("bounded recursive producer must finish")
}

#[test]
fn owned_signed_function_guards_keep_integer_sorted_input() {
    owned_guard_case("Integer", true);
}
#[test]
fn owned_signed_function_guards_refuse_integer_reversed_input() {
    owned_guard_case("Integer", false);
}
#[test]
fn owned_signed_function_guards_keep_string_sorted_input() {
    owned_guard_case("String", true);
}
#[test]
fn owned_signed_function_guards_refuse_string_reversed_input() {
    owned_guard_case("String", false);
}
