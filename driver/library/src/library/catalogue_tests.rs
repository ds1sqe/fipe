use super::*;
use crate::{
    ast::syntax::{self, Expected, Reason},
    library::{self, BindingError, Limits},
    resolve,
    token::{lexical, Span},
};
use alloc::vec;
use fipe_base::error::find;

#[test]
fn direct_reasons_keep_their_values_and_entries() {
    let missing = library::prepare(
        &[],
        &["absent"],
        &decl::Declarations::new(),
        Limits {
            modules: 0,
            source_bytes: 0,
        },
    )
    .unwrap_err();
    for (error, id, detail) in [
        (
            Error::InvalidName("a\n'b".into()),
            "LIB001",
            "invalid library source name 'a\\n\\'b'",
        ),
        (
            Error::Duplicate("std".into()),
            "LIB002",
            "repeated library source 'std'",
        ),
        (missing, "LIB003", "missing library source 'absent'"),
        (
            Error::Cycle("a".into()),
            "LIB004",
            "dependency cycle through 'a'",
        ),
        (
            Error::Collision("math".into()),
            "LIB005",
            "library source 'math' has the name of a host module",
        ),
        (
            Error::ModuleLimit,
            "LIB006",
            "library module limit exceeded",
        ),
        (
            Error::SourceByteLimit,
            "LIB007",
            "library source byte limit exceeded",
        ),
        (
            different_dependencies(),
            "LIB008",
            "source 'shape' declares ['a', 'a', 'z'] but imports ['a', 'p']",
        ),
    ] {
        let entry = find(id).unwrap();
        assert_eq!(error.entry(), Some(entry));
        assert_eq!(error.kind(), Some(entry.kind));
        assert_eq!(
            error.diagnostic(&[], &[]),
            format!("{}: {detail}", entry.label())
        );
    }
}

fn different_dependencies() -> Error {
    let empty = Source {
        name: "a",
        text: "",
        dependencies: &[],
    };
    let sources = [
        Source {
            name: "shape",
            text: "use p\nuse a",
            dependencies: &["z", "a", "a"],
        },
        empty,
        Source { name: "p", ..empty },
        Source { name: "z", ..empty },
    ];
    library::prepare(
        &sources,
        &["shape"],
        &decl::Declarations::new(),
        Limits {
            modules: 4,
            source_bytes: 128,
        },
    )
    .unwrap_err()
}

#[test]
fn each_binding_reason_keeps_all_three_names_on_one_line() {
    for (reason, id, detail) in [
        (
            BindingError::InvalidName,
            "LIB009",
            "invalid name in a library binding",
        ),
        (
            BindingError::Duplicate,
            "LIB010",
            "repeated local name for this owner",
        ),
        (
            BindingError::MissingOwner,
            "LIB011",
            "missing binding owner",
        ),
        (
            BindingError::MissingTarget,
            "LIB012",
            "missing binding target",
        ),
        (
            BindingError::Collision,
            "LIB013",
            "local name already in use",
        ),
    ] {
        let error = Error::Binding {
            owner: "my\nowner".into(),
            local: "lo\tcal".into(),
            target: "the\rtarget".into(),
            reason,
        };
        let entry = find(id).unwrap();
        assert_eq!(reason.entry(), entry);
        assert_eq!(reason.kind(), Kind::Name);
        assert_eq!(error.entry(), Some(entry));
        assert_eq!(error.kind(), Some(Kind::Name));
        assert_eq!(error.diagnostic(&[], &[]), format!(
            "{}: {detail} (owner 'my\\nowner', local 'lo\\tcal', target 'the\\rtarget')",
            entry.label()
        ));
    }
}

#[test]
fn syntax_lists_keep_the_lexical_and_parser_reasons_without_a_source() {
    let error = Error::Syntax {
        name: "box.item".into(),
        errors: vec![
            syntax::Error {
                span: Span::default(),
                reason: Reason::Lexical(lexical::Reason::BadEscape),
            },
            syntax::Error {
                span: Span::default(),
                reason: Reason::Expected(Expected::Expression),
            },
        ],
    };
    assert_eq!(error.entry(), find("LEX002"));
    assert_eq!(error.kind(), Some(Kind::Syntax));
    assert_eq!(
        error.diagnostic(&[], &[]),
        "box.item: error[LEX002] lex.bad-escape: invalid escape\n\
         box.item: error[SYN002] syntax.expected: expected an expression"
    );
}

#[test]
fn a_check_locates_the_generated_import_and_the_prepared_body_separately() {
    let span = Span { start: 4, end: 8 };
    let error = Error::Check {
        name: "box.item".into(),
        errors: vec![
            check::Error::Syntax(syntax::Error {
                span,
                reason: Reason::Expected(Expected::Name),
            }),
            check::Error::FileResolve {
                stem: "box.item".into(),
                error: resolve::Error {
                    span,
                    reason: resolve::Reason::UnknownName,
                },
            },
        ],
    };
    let body = Source {
        name: "box.item",
        text: "\n\n\n nope",
        dependencies: &[],
    };
    assert_eq!(error.entry(), find("SYN002"));
    assert_eq!(error.kind(), Some(Kind::Syntax));
    assert_eq!(error.diagnostic(&[body], &[]),
        "generated import for box.item (use self.item):1:5: error[SYN002] syntax.expected: expected a name\n\
         box.item:4:2: error[RES003] resolve.unknown-name: unknown name"
    );
    assert_eq!(
        error.diagnostic(&[], &[]).lines().nth(1),
        Some("box.item: error[RES003] resolve.unknown-name: unknown name")
    );
}

#[test]
fn empty_lists_have_no_cause() {
    for (error, expected) in [
        (
            Error::Syntax {
                name: "box".into(),
                errors: vec![],
            },
            "no syntax diagnostics for 'box'",
        ),
        (
            Error::Check {
                name: "box".into(),
                errors: vec![],
            },
            "no check diagnostics for 'box'",
        ),
    ] {
        assert_eq!(error.entry(), None);
        assert_eq!(error.kind(), None);
        assert_eq!(error.diagnostic(&[], &[]), expected);
    }
}

#[test]
fn the_caller_supplies_the_prelude_used_for_checking() {
    let error = Error::Check {
        name: "math".into(),
        errors: vec![check::Error::Compile {
            origin: Origin::Prelude,
            span: Span { start: 4, end: 9 },
            what: check::Evaluated::Demand,
            reason: crate::value::Reason::DivideByZero,
        }],
    };
    let message = "error[CHK002] check.divide-by-zero: the value demanded at compile time Faults: division by zero";
    assert_eq!(error.diagnostic(&[], &[]), format!("prelude: {message}"));
    assert_eq!(
        error.diagnostic(&[], &[("prelude", "\n\n\n 1 / 0")]),
        format!("prelude:4:2: {message}")
    );
}
