//! Payload casts and entry conditions in marked pipelines.

use super::*;

#[test]
fn marked_pipe_records_payload_bytes_conversion() {
    let text = "take: Vec<U8> -> Integer = xs => len xs\nr: Result<String, String> = Ok \"abc\"\nr |: take";
    let (_, typed, errors) = check(text, &Declarations::new());
    assert!(errors.is_empty(), "{errors:?}");
    assert!(typed
        .casts
        .iter()
        .flatten()
        .any(|cast| cast.row == CastRow::Bytes));
    let (_, _, errors) = check(&text.replace("|:", "|"), &Declarations::new());
    assert!(
        errors.iter().any(|error| matches!(
            error.reason,
            fipe::infer::Reason::OutcomeText { .. }
        )),
        "{errors:?}"
    );
}

#[test]
fn marked_payload_entries_retain_the_receiving_call() {
    let text = "take: U8 -> Integer = n => n\nr: Result<String,String> = Ok \"7\"\nr |: take";
    let (module, typed, errors) = check(text, &Declarations::new());
    assert!(errors.is_empty(), "{errors:?}");
    let fipe::ast::Entry::Line(line) = module.entries.last().unwrap() else {
        panic!("pipe line")
    };
    let fipe::ast::ExprKind::Pipe { left, right, .. } =
        module.expr(*line).unwrap().kind
    else {
        panic!("marked pipe")
    };
    let receiving = module.expr(right).unwrap().span;
    let entries: Vec<_> = typed
        .checks
        .iter()
        .filter(|check| check.value == Some(left))
        .collect();
    assert!(!entries.is_empty());
    assert!(entries
        .iter()
        .all(|check| check.receiving_call == Some(receiving)));
}

const MARKED_PRIME: &str = "trial = n d => if d * d > n { True } else { if n % d == 0 { False } else { trial n (d + 1) } }\nis_prime = n => n > 1 && trial n 2\ntype Prime: Integer where is_prime self\ntake: Prime -> Integer = n => n\n";

#[test]
fn marked_compile_entries_keep_payload_context_budget_and_left_validation() {
    use fipe::{
        check::{self, Options},
        lex::lex,
        parse::parse,
    };
    let declarations = Declarations::new();
    let active =
        format!("{MARKED_PRIME}r: Result<Integer,String> = Ok 7\nr |: take");
    let module = parse(lex(&active)).unwrap();
    let proved =
        check::check(&module, &declarations, &[], Options::default()).unwrap();
    assert!(!proved.plan.iter().any(|entry| entry.label == "Prime"));
    let budgeted = check::check(
        &module,
        &declarations,
        &[],
        Options {
            compile_budget: 1,
            ..Options::default()
        },
    )
    .unwrap();
    assert!(budgeted.plan.iter().any(|entry| entry.label == "Prime"
        && entry.reason == fipe::hir::Reason::CompileBudget));
    let invalid_left = format!(
        "{MARKED_PRIME}n: Prime = 8\nr: Result<Prime,String> = Ok n\nr |: take"
    );
    let module = parse(lex(&invalid_left)).unwrap();
    let errors = check::check(&module, &declarations, &[], Options::default())
        .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| matches!(error, check::Error::Compile { .. })),
        "{errors:?}"
    );
}

#[test]
fn nested_marked_parameter_entries_preserve_relative_element_path() {
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub values: Result<Vec<Integer>,String>")
        .unwrap();
    let text = "use host\ntake: Vec<U8> -> Integer = xs => len xs\nhost.values |: take";
    let (module, typed, errors) = check(text, &declarations);
    assert!(errors.is_empty(), "{errors:?}");
    let fipe::ast::Entry::Line(line) = module.entries.last().unwrap() else {
        panic!("pipe line")
    };
    let fipe::ast::ExprKind::Pipe { right, .. } =
        module.expr(*line).unwrap().kind
    else {
        panic!("marked pipe")
    };
    let stage = module.expr(right).unwrap().span;
    assert!(
        typed
            .checks
            .iter()
            .any(|entry| entry.receiving_call == Some(stage)
                && entry.path == vec![fipe::hir::Projection::Element]),
        "{:?}",
        typed.checks
    );
}

#[test]
fn contextual_entry_does_not_answer_effectful_left_during_checking() {
    use fipe::{
        check::{self, Options},
        embed::{Outcome, Request},
        lex::lex,
        parse::parse,
        vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations.module("host", "pub tick: () -> ()").unwrap();
    let text=format!("{MARKED_PRIME}use host\nr: Result<Integer,String> = Ok 7\n{{ host.tick ()\nr }} |: take");
    let module = parse(lex(&text)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], Options::default()).unwrap();
    // The value after the host call is exact but not ready at compile
    // (07-checks §The plan), so its test stays open as unknown input.
    assert!(
        unit.plan.iter().any(|entry| entry.label == "Prime"
            && entry.reason == fipe::hir::Reason::UnknownInput),
        "{:?}",
        unit.plan
    );
    {
        let tables = unit.tables();
        let stage = tables
            .nodes
            .iter()
            .find_map(|node| match node.kind {
                fipe::hir::Kind::Marked { stage, .. } => Some(stage),
                _ => None,
            })
            .expect("marked receiving stage");
        let fipe::hir::Kind::Call { supplies, .. } = &tables.nodes[stage].kind
        else {
            panic!("receiving call")
        };
        assert!(supplies.iter().any(|supply| matches!(tables.nodes[supply.value].kind,
            fipe::hir::Kind::Enter {entry,..} if tables.entries[entry].label=="Prime"
                && tables.entries[entry].reason==fipe::hir::Reason::UnknownInput)));
    }

    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("runtime tick")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "tick"
    );
    assert_eq!(arguments, vec![fipe::value::Value::Unit]);
    assert!(machine.abandon());
}

#[test]
fn nested_compile_entries_preserve_all_enclosing_marked_conditions() {
    use fipe::{
        check::{self, Options},
        lex::lex,
        parse::parse,
    };
    let declarations = Declarations::new();
    let prefix=format!("{MARKED_PRIME}combine: Result<Integer,String> -> Integer -> Integer = inner n => n\ninner: Result<Integer,String> = Ok 8\n");
    for tail in [
        "outer: Result<Integer,String> = Err \"outer\"\nouter |: combine (inner |: take)",
        "outer: Result<Integer,String> = Ok 1\nmiddle: Result<Integer,String> = Err \"middle\"\nouter |: combine (middle |: combine (inner |: take))",
        "outer: Result<Integer,String> = Ok 1\nouter |: combine (if False { inner |: take } else { Ok 0 })",
        "outer: Maybe<Integer> = Just 1\nouter |! (inner |: take)",
    ] {
        let text=format!("{prefix}{tail}");
        let (..,typed,errors)=super::check(&text,&declarations);
        assert!(errors.is_empty(),"{errors:?}");
        assert!(typed.checks.iter().any(|check| check.name=="Prime" && check.reason==fipe::typed::CheckReason::CompileTimeEvaluation),"{:?}",typed.checks);
        let module=parse(lex(&text)).unwrap();
        let unit=check::check(&module,&declarations,&[],Options::default()).unwrap();
        assert!(unit.plan.iter().any(|entry| entry.label=="Prime"),"inactive/conditional must not be falsely proved");
    }
    let text=format!("{prefix}outer: Result<Integer,String> = Ok 1\nouter |: combine (inner |: take)");
    let module = parse(lex(&text)).unwrap();
    let errors = check::check(&module, &declarations, &[], Options::default())
        .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| matches!(error, check::Error::Compile { .. })),
        "{errors:?}"
    );
}

#[test]
fn marked_applied_stage_keeps_the_actual_inner_call_binding() {
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub flags: Result<Bool,String>")
        .unwrap();
    let source="use host\ntype Ready: Bool where self\ntake: Ready -> Integer -> Integer -> Integer = gate xs => (n => xs + n)\nhost.flags |: take 7 1";
    let (module, typed, errors) = check(source, &declarations);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        typed.bound.values().any(|bound| bound.applied.len() == 1
            && bound
                .supplies
                .iter()
                .any(|(_, s)| matches!(s, fipe::typed::Supply::Pipe(_)))),
        "actual applied bound required"
    );
    let fipe::ast::Entry::Line(line) = module.entries.last().unwrap() else {
        panic!("pipe line")
    };
    let fipe::ast::ExprKind::Pipe { right, .. } =
        module.expr(*line).unwrap().kind
    else {
        panic!("marked pipe")
    };
    let stage = module.expr(right).unwrap().span;
    assert!(
        typed.checks.iter().any(|entry| entry.name == "Ready"
            && entry.receiving_call == Some(stage)),
        "receiving limit entry: {:?}",
        typed.checks
    );
}
