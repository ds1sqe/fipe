//! Supplied host operations, default selection and invalid replies.

use super::*;

fn assert_supplied_host_rows(
    program: &Program,
    source: &str,
    expression: &str,
    expected: &[&str],
) {
    let tables = program.tables.borrow();
    assert!(!tables.has_resources);
    let prelude = value::Prelude::new(&tables);
    let key = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Key")
        .unwrap();
    for label in expected {
        if *label == "default" && expression == "probe.Key.default" {
            let actual = hir::Type::Meaning {
                index: key,
                arguments: vec![hir::Type::Meaning {
                    index: prelude.integer.expect("actual Integer meaning"),
                    arguments: Vec::new(),
                }],
            };
            let start = source.find(expression).expect("direct default call");
            let span = token::Span {
                start,
                end: start + expression.len(),
            };
            let declarations: Vec<_> = tables
                .nodes
                .iter()
                .filter_map(|node| {
                    let hir::Kind::Declared(index) = node.kind else {
                        return None;
                    };
                    let declaration = &tables.declarations[index];
                    (declaration.label == "default"
                        && tables.namespaces[declaration.namespace] == "probe"
                        && node.span == span
                        && node.ty == actual)
                        .then_some(index)
                })
                .collect();
            assert!(
                !declarations.is_empty(),
                "actual direct Host default IR has Key<Integer> result"
            );
            assert!(program.bodies.iter().any(|body| body.blocks.iter().any(|block| {
                matches!(&block.terminator, mir::Terminator::Call { callee: mir::Callee::Host(index), dest, .. }
                    if declarations.contains(index) && body.locals[*dest].ty == actual)
            })), "actual direct Host MIR destination retains full Key<Integer> result");
        } else {
            assert!(tables.dispatch.iter().filter(|member| member.label == *label).flat_map(|member| &member.rows).any(|row| matches!(row.receiver, hir::Type::Meaning { index, .. } if index == key) && matches!(row.target, hir::Implementation::Declared(_))), "actual Key-owned {label} row");
        }
    }
    if expression == "Holder.default" {
        assert!(tables.nodes.iter().any(|node| matches!(node.kind, hir::Kind::Declared(index) if tables.declarations[index].label == "default")), "enclosing default retains its supplied child declaration");
        assert!(tables.nodes.iter().any(|node| matches!(node.kind, hir::Kind::Call { callee, .. } if matches!(tables.nodes[callee].kind, hir::Kind::Constructor { meaning, .. } if tables.meanings[meaning].label == "Holder"))), "public enclosing default constructs Holder");
    }
}

/// Drive the same supplied Host rows through VM and the framed native channel.
fn supplied_host_family_case(
    name: &str,
    expression: &str,
    expected: &[&str],
    wrong: bool,
) {
    let header = "pub type Key<T>: Eq & Ord & Show & Len & Add & Zero & Default { pub n: T }\nimpl Key<T>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Key<T>: Ord { cmp: Self -> (self: Self) -> Ordering }\nimpl Key<T>: Show { show: (self: Self) -> String }\nimpl Key<T>: Len { len: (self: Self) -> Natural }\nimpl Key<T>: Add { add: Self -> (self: Self) -> Self }\nimpl Key<T>: Zero { zero: Self }\nimpl Key<T>: Default { default: Self }\npub keep: Key<Integer> -> ()\npub keep_wrong: Key<String> -> ()\npub after: ()";
    let default_setup = if expression == "Holder.default" {
        "type Holder: Default { item: probe.Key<Integer> }\n"
    } else {
        ""
    };
    let annotation = if expression == "probe.Key.default" {
        ": probe.Key<Integer>"
    } else {
        ""
    };
    let source = format!("use probe\n{default_setup}x: probe.Key<Integer> = probe.Key 1\ny: probe.Key<Integer> = probe.Key 2\nprobe.keep x\nprobe.keep_wrong (probe.Key \"wrong\")\nempty: Vec<probe.Key<Integer>> = []\nanswer{annotation} = with lang \"audit\" {{ {expression} }}\nprobe.after\nanswer");
    let (unit, program) =
        Unit::new(&source, vec![("probe".into(), header.into())], vec![])
            .expect("supplied Host family is admitted");
    assert_supplied_host_rows(&program, &source, expression, expected);
    let tables = program.tables.borrow();
    let reply = |request: &Request,
                 saved: &mut (Option<Value>, Option<Value>)| {
        supplied_host_reply(&tables, request, saved, wrong)
    };
    let on_vm = |budget| {
        let mut saved = (None, None);
        host_run_vm(&program, budget, |request| reply(request, &mut saved))
    };
    let whole = on_vm(None);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| {
            let Request::Call { declaration, .. } = request else {
                panic!("call")
            };
            tables.declarations[*declaration].label.as_str()
        })
        .collect();
    let wanted: Vec<_> = ["keep", "keep_wrong"]
        .into_iter()
        .chain(expected.iter().copied())
        .chain((!wrong).then_some("after"))
        .collect();
    assert_eq!(labels, wanted, "VM actual connected producer");
    if wrong {
        let fault = whole
            .0
            .as_ref()
            .expect_err("wrong reply refuses before after");
        assert!(
            matches!(&fault.reason, Reason::Host(message) if message.starts_with("the reply is not "))
        );
        let call_source = expression;
        let start = source.find(call_source).expect("the tested call");
        assert_eq!(
            fault.span,
            token::Span {
                start,
                end: start + call_source.len()
            },
            "Host refusal uses the actual current call"
        );
        assert_eq!(tables.namespaces[fault.namespace], "main");
    } else {
        assert!(whole.0.is_ok());
    }
    let executable = common::executable(name, &unit, &program);
    let on_native = |budget: Option<u64>| {
        let mut saved = (None, None);
        host_run_native(&executable, budget, |request| {
            reply(request, &mut saved)
        })
    };
    assert_eq!(
        on_native(None),
        whole,
        "whole result/Fault identity, calls/environment/lines, units and exit"
    );
    for limit in [whole.3 / 3, whole.3 / 2, whole.3.saturating_sub(1)] {
        let vm = on_vm(Some(limit));
        assert!(
            matches!(&vm.0, Err(fault) if fault.reason == Reason::Budget),
            "cut budget is nonvacuous"
        );
        assert_eq!(
            on_native(Some(limit)),
            vm,
            "same budget {limit} observes exactly the same boundary"
        );
    }
}

#[test]
fn supplied_host_eq_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-eq",
        "(x, 0) == (y, 0)",
        &["eq"],
        false,
    );
}

#[test]
fn supplied_host_cmp_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-cmp",
        "[(x, 0), (y, 0)] | sort",
        &["cmp"],
        false,
    );
}

#[test]
fn supplied_host_show_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-show",
        "show (x, 0)",
        &["show"],
        false,
    );
}

#[test]
fn supplied_host_len_matches_the_vm() {
    supplied_host_family_case("supplied-host-len", "len x", &["len"], false);
}

#[test]
fn supplied_host_add_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-add",
        "sum [x, y]",
        &["add"],
        false,
    );
}

#[test]
fn supplied_host_zero_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-zero",
        "sum empty",
        &["zero"],
        false,
    );
}

#[test]
fn supplied_host_default_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-default",
        "probe.Key.default",
        &["default"],
        false,
    );
}

#[test]
fn supplied_host_holder_default_matches_the_vm() {
    supplied_host_family_case(
        "supplied-host-holder_default",
        "Holder.default",
        &["default"],
        false,
    );
}

#[test]
fn supplied_host_scalar_reply_fails_before_later_effects() {
    supplied_host_family_case(
        "supplied-host-bad-scalar",
        "(x, 0) == (y, 0)",
        &["eq"],
        true,
    );
}

#[test]
fn supplied_host_generic_reply_fails_before_later_effects() {
    supplied_host_family_case(
        "supplied-host-bad-generic",
        "probe.Key.default",
        &["default"],
        true,
    );
}
