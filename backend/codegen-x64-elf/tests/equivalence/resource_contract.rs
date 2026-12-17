//! Check resource call sites, bindings, persistence and invalid replies.

use super::*;

fn resource_contract_expressions(module: &ast::Module) -> Vec<&ast::Expr> {
    use fipe_ast::ast::{ArgumentKind, Entry, ExprKind};
    let mut pending = Vec::new();
    for entry in &module.entries {
        if let Entry::Line(expression) = entry {
            pending.push(*expression);
        }
    }
    let mut expressions = Vec::new();
    while let Some(id) = pending.pop() {
        let expression = module.expr(id).expect("actual fixture expression");
        expressions.push(expression);
        match &expression.kind {
            ExprKind::Bind { value, .. } | ExprKind::Field { value, .. } => {
                pending.push(*value);
            }
            ExprKind::Call {
                callee, arguments, ..
            } => {
                pending.push(*callee);
                for argument in arguments {
                    match &argument.kind {
                        ArgumentKind::Positional(value) => pending.push(*value),
                        ArgumentKind::Flag { value, .. } => {
                            pending.extend(*value);
                        }
                    }
                }
            }
            ExprKind::Group(parts) | ExprKind::Tuple(parts) => {
                pending.extend(parts.iter().copied());
            }
            ExprKind::Arms(arms) => {
                for arm in arms {
                    pending.extend(arm.guard);
                    pending.push(arm.body);
                }
            }
            ExprKind::Name(_)
            | ExprKind::Literal(_)
            | ExprKind::Instance { .. } => {}
            other => {
                panic!("unexpected connected fixture expression: {other:?}")
            }
        }
    }
    expressions
}

pub fn resource_contract_site(
    report: &session::Report,
    program: &Program,
    label: &str,
) -> (token::Span, usize) {
    use fipe_ast::ast::ExprKind;
    let module = report.module.as_ref().unwrap();
    let mut sites = Vec::new();
    for expression in resource_contract_expressions(module) {
        let ExprKind::Call { callee, .. } = &expression.kind else {
            continue;
        };
        let ExprKind::Name(name) = &module.expr(*callee).unwrap().kind else {
            continue;
        };
        if name.segments.as_slice() == ["api", label] {
            sites.push(expression.span);
        }
    }
    let [span] = sites.as_slice() else {
        panic!("one actual api.{label} AST call");
    };
    let tables = program.tables.borrow();
    let nodes: Vec<_> = tables
        .nodes
        .iter()
        .filter(|node| {
            if node.span != *span {
                return false;
            }
            let hir::Kind::Call { callee, .. } = node.kind else {
                return false;
            };
            let hir::Kind::Declared(index) = tables.nodes[callee].kind else {
                return false;
            };
            let declared = &tables.declarations[index];
            tables.namespaces[declared.namespace] == "api"
                && declared.label == label
        })
        .collect();
    let [node] = nodes.as_slice() else {
        panic!("one actual checked api.{label} call");
    };
    (*span, node.namespace)
}

fn resource_contract_fault(
    outcome: Outcome<Result<Value, Fault>>,
    site: (token::Span, usize),
    message: &str,
) {
    let Outcome::Done(Err(fault)) = outcome else {
        panic!("located refusal: {outcome:?}");
    };
    assert_eq!((fault.span, fault.namespace), site);
    assert_eq!(fault.reason, Reason::Host(message.to_owned()));
}

fn resource_contract_withdraw(
    session: &mut session::Session,
    machine: &mut Machine,
    report: &session::Report,
) {
    let undo = session.withdraw(report.accepted.unwrap()).unwrap();
    machine.withdraw(&undo);
}

pub fn resource_contract_wrong_replies(
    session: &mut session::Session,
    machine: &mut Machine,
    owner: &ResourceContractOwner,
    original: &Value,
) {
    for (label, message) in [
        ("wrong_nominal", "the reply is not an Other"),
        ("wrong_argument", "the reply is not a Buffer"),
    ] {
        let source = format!("_ = api.{label} ()\napi.after ()");
        let (report, program) = resource_contract_line(session, &source);
        let outcome = machine.run(&program);
        assert_eq!(
            resource_contract_request(outcome, machine, label),
            [Value::Unit]
        );
        let site =
            resource_contract_site(&report, machine.program().unwrap(), label);
        assert_ne!(machine.pending_resource_type().unwrap(), owner.witness);
        resource_contract_fault(
            machine.reply(&program, Reply::Value(Ok(original.clone()))),
            site,
            message,
        );
        resource_contract_withdraw(session, machine, &report);
        assert_eq!(owner.acquisitions, 1);
        assert_eq!(owner.accesses, 1);
    }
}

pub fn resource_contract_foreign(
    session: &mut session::Session,
    machine: &mut Machine,
    owner: &mut ResourceContractOwner,
    original: &Value,
) {
    let (report, program) =
        resource_contract_line(session, "api.info (api.echo alias)");
    let outcome = machine.run(&program);
    let arguments = resource_contract_request(outcome, machine, "echo");
    let [argument] = arguments.as_slice() else {
        panic!("echo receiver");
    };
    resource_contract_same_alias(argument, original);
    let site =
        resource_contract_site(&report, machine.program().unwrap(), "info");
    let pending = machine.pending_resource_type().unwrap();
    assert_eq!(pending, owner.witness);
    let foreign = value::resource::ResourceDomain::new()
        .issue(&pending, owner.key.clone());
    let outcome = machine.reply(&program, Reply::Value(Ok(foreign.clone())));
    let arguments = resource_contract_request(outcome, machine, "info");
    let [argument] = arguments.as_slice() else {
        panic!("foreign receiver");
    };
    resource_contract_same_alias(argument, &foreign);
    assert_eq!(
        owner.info(argument, machine.program().unwrap()),
        Err(String::from("foreign buffer owner"))
    );
    resource_contract_fault(
        machine.reply(
            &program,
            Reply::Value(Err(String::from("foreign buffer owner"))),
        ),
        site,
        "foreign buffer owner",
    );
    resource_contract_withdraw(session, machine, &report);
    assert_eq!(owner.accesses, 1);

    let (_, program) = resource_contract_line(session, "read ()");
    let outcome = machine.run(&program);
    let arguments = resource_contract_request(outcome, machine, "info");
    let [argument] = arguments.as_slice() else {
        panic!("healthy retained closure");
    };
    resource_contract_same_alias(argument, original);
    let reply = owner.info(argument, machine.program().unwrap());
    assert!(matches!(
        machine.reply(&program, Reply::Value(reply)),
        Outcome::Done(Ok(Value::Record(_)))
    ));
    assert_eq!(owner.accesses, 2);
}

pub fn resource_contract_revoked(
    session: &mut session::Session,
    machine: &mut Machine,
    owner: &mut ResourceContractOwner,
    original: &Value,
    info_site: (token::Span, usize),
) {
    owner.revoke();
    let (report, program) = resource_contract_line(session, "read ()");
    let outcome = machine.run(&program);
    let arguments = resource_contract_request(outcome, machine, "info");
    let [argument] = arguments.as_slice() else {
        panic!("revoked retained closure");
    };
    resource_contract_same_alias(argument, original);
    let reply = owner.info(argument, machine.program().unwrap());
    assert_eq!(reply, Err(String::from("revoked buffer entry")));
    resource_contract_fault(
        machine.reply(&program, Reply::Value(reply)),
        info_site,
        "revoked buffer entry",
    );
    resource_contract_withdraw(session, machine, &report);
    assert_eq!(owner.acquisitions, 1);
    assert_eq!(owner.accesses, 2);
    assert!(owner.payload.is_none());
}

pub fn resource_contract_persistence(
    declarations: &decl::Declarations,
    source: &str,
    program: &Program,
    original: &Value,
    saved: &Value,
) {
    let denied =
        parse::parse(lex::lex("use api\nx: api.Buffer<()> = b\"x\"")).unwrap();
    assert!(check::check(
        &denied,
        declarations,
        &[],
        check::Options::default(),
    )
    .is_err());
    let ordinary =
        parse::parse(lex::lex("use api\np: api.Packet = b\"x\"")).unwrap();
    let unit =
        check::check(&ordinary, declarations, &[], check::Options::default())
            .unwrap();
    assert!(unit.tables().nodes.iter().any(|node| matches!(
        node.kind,
        hir::Kind::Cast {
            row: hir::CastRow::Codec,
            ..
        }
    )));
    resource_value_boundary_assert_roots(original);
    // Done's displayed-function path must still scan the real capture.
    resource_value_boundary_assert_roots(saved);
    let unit = Unit {
        sources: vec![
            (String::from("main"), RESOURCE_CONTRACT_MAIN.to_owned()),
            (String::from("api"), source.to_owned()),
        ],
        files: vec![],
        fingerprint: codec::fingerprint(program),
    };
    let decoded = Unit::decode(&unit.encode()).unwrap();
    assert_eq!(decoded, unit);
    assert_eq!(decoded.source("api"), Some(source));
    let expected = "error[NAT009] native.raw-resources: raw native input cannot use resource declarations";
    assert_eq!(
        Unit::new(
            RESOURCE_CONTRACT_MAIN,
            vec![(String::from("api"), source.to_owned())],
            vec![],
        )
        .unwrap_err(),
        expected
    );
    assert_eq!(unit.compile().unwrap_err(), expected);
    assert_eq!(decoded.compile().unwrap_err(), expected);
    assert_eq!(codec::ensure_resource_free(program).unwrap_err(), expected);
    common::assert_native_emitters_refuse(program, expected);
    let ir =
        program.with_native_transport(|p| fipe_codegen_llvm::module(p, b""));
    assert_eq!(ir.unwrap_err(), expected);
    let (ordinary, control) = Unit::new(
        "use api\np: api.Packet = b\"x\"\n7",
        vec![(String::from("api"), String::from("pub type Packet"))],
        vec![],
    )
    .unwrap();
    assert!(!control.with_native_transport(lower).unwrap().is_empty());
    assert!(Unit::decode(&ordinary.encode()).unwrap().compile().is_ok());
}

pub fn resource_contract_bindings(
    report: &session::Report,
    machine: &Machine,
    original: &Value,
) -> Value {
    let mut saved = None;
    let mut alias_names = Vec::new();
    for (index, value) in machine.globals() {
        let tables = machine.program().unwrap().tables.borrow();
        match tables.definitions[index].label.as_str() {
            name @ ("b" | "alias") => {
                resource_contract_same_alias(value, original);
                alias_names.push(name.to_owned());
            }
            "read" => {
                let Value::Function(closure) = value else {
                    panic!("actual read closure");
                };
                let program = machine.program().unwrap();
                let body = &program.bodies[closure.body];
                assert_eq!(body.arity, 1);
                assert_eq!(body.captures, closure.captures.len());
                assert_eq!(body.captures, 1);
                let node = &tables.nodes[body.node];
                assert!(matches!(node.kind, hir::Kind::Function { .. }));
                assert!(resource_contract_expressions(
                    report.module.as_ref().unwrap()
                )
                .iter()
                .any(|expression| expression.span == node.span
                    && matches!(&expression.kind, ast::ExprKind::Arms(_))));
                let aliases: Vec<_> = closure
                    .captures
                    .iter()
                    .chain(&closure.filled)
                    .filter(|value| matches!(value, Value::Resource(_)))
                    .collect();
                let [alias] = aliases.as_slice() else {
                    panic!("one real resource capture");
                };
                resource_contract_same_alias(alias, original);
                saved = Some(value.clone());
            }
            _ => {}
        }
    }
    alias_names.sort();
    assert_eq!(alias_names, ["alias", "b"]);
    saved.expect("stored original read closure")
}
