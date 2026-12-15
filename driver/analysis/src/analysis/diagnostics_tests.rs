use super::*;
use crate::types::Type;

#[test]
fn lexical_catalog_covers_current_variants() {
    let cases = [
        (lexical::Reason::UnterminatedQuote, "lex.unterminated-quote"),
        (lexical::Reason::BadEscape, "lex.bad-escape"),
        (lexical::Reason::InvalidUtf8, "lex.invalid-utf8"),
        (lexical::Reason::Stray('x'), "lex.stray"),
    ];
    for (reason, expected) in cases {
        assert_eq!(lexical(reason), expected);
        assert_eq!(reason.entry().code, lexical(reason));
    }
}

#[test]
fn syntax_catalog_covers_current_variants() {
    let cases = [
        (
            syntax::Reason::Lexical(lexical::Reason::BadEscape),
            "lex.bad-escape",
        ),
        (
            syntax::Reason::InvalidTokenStream,
            "syntax.invalid-token-stream",
        ),
        (
            syntax::Reason::Expected(syntax::Expected::Expression),
            "syntax.expected",
        ),
        (
            syntax::Reason::OperatorInArguments,
            "syntax.operator-in-arguments",
        ),
        (
            syntax::Reason::ApplicationInOperator,
            "syntax.application-in-operator",
        ),
        (
            syntax::Reason::ChainedComparison,
            "syntax.chained-comparison",
        ),
        (
            syntax::Reason::FlagValueMustTouch,
            "syntax.flag-value-must-touch",
        ),
        (syntax::Reason::ArmsNeedGroup, "syntax.arms-need-group"),
        (
            syntax::Reason::MixedArmsAndLines,
            "syntax.mixed-arms-and-lines",
        ),
        (
            syntax::Reason::InvalidRestPattern,
            "syntax.invalid-rest-pattern",
        ),
        (
            syntax::Reason::CommaBeforeLineBreak,
            "syntax.comma-before-line-break",
        ),
        (syntax::Reason::NestingLimit, "syntax.nesting-limit"),
        (syntax::Reason::DepthLimit, "syntax.depth-limit"),
        (syntax::Reason::BindingValue, "syntax.binding-value"),
        (syntax::Reason::EitherNot, "syntax.either-not"),
        (syntax::Reason::UnattachedDoc, "syntax.unattached-doc"),
    ];
    for (reason, expected) in cases {
        assert_eq!(syntax(reason), expected);
        assert_eq!(reason.entry().code, syntax(reason));
    }
}

#[test]
fn resolution_catalog_covers_current_variants() {
    let cases = [
        (resolve::Reason::DefaultScope, "resolve.default-scope"),
        (resolve::Reason::SelfDefault, "resolve.self-default"),
        (resolve::Reason::UnknownName, "resolve.unknown-name"),
        (
            resolve::Reason::UnknownNameIn {
                module: String::new(),
                name: String::new(),
            },
            "resolve.unknown-name-in",
        ),
        (
            resolve::Reason::NoGate {
                name: String::new(),
            },
            "resolve.no-gate",
        ),
        (resolve::Reason::TimingForm, "resolve.timing-form"),
        (resolve::Reason::UnknownType, "resolve.unknown-type"),
        (
            resolve::Reason::CaseRule { uppercase: true },
            "resolve.case-rule",
        ),
        (
            resolve::Reason::Duplicate {
                first: Span::default(),
            },
            "resolve.duplicate",
        ),
        (resolve::Reason::DeclarationForm, "resolve.declaration-form"),
        (
            resolve::Reason::SelfOutsideBody,
            "resolve.self-outside-body",
        ),
        (resolve::Reason::UnknownModule, "resolve.unknown-module"),
        (resolve::Reason::NotExported, "resolve.not-exported"),
        (resolve::Reason::UnknownMember, "resolve.unknown-member"),
        (
            resolve::Reason::ImplOutsideModule,
            "resolve.impl-outside-module",
        ),
        (resolve::Reason::LimitedImpl, "resolve.limited-impl"),
        (resolve::Reason::UnknownField, "resolve.unknown-field"),
        (
            resolve::Reason::PrivateField {
                field: String::new(),
            },
            "resolve.private-field",
        ),
        (
            resolve::Reason::PrivateMember {
                member: String::new(),
            },
            "resolve.private-member",
        ),
        (resolve::Reason::ImportCycle, "resolve.import-cycle"),
        (resolve::Reason::NoMain, "resolve.no-main"),
        (
            resolve::Reason::NotYetChecked {
                form: resolve::Unchecked::Affix,
            },
            "resolve.not-yet-checked",
        ),
        (
            resolve::Reason::NumericName {
                upper: String::new(),
            },
            "resolve.numeric-name",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(resolution(&reason), expected);
        assert_eq!(reason.entry().code, resolution(&reason));
    }
}

#[test]
fn typing_catalog_heads_and_constraints() {
    let cases = [
        (
            infer::Reason::Spots {
                problem: crate::decl::SpotProblem::Duplicate(String::new()),
            },
            "type.spots",
        ),
        (infer::Reason::TypeDepth, "type.type-depth"),
        (
            infer::Reason::CallReading {
                style: crate::ast::CallStyle::Space,
            },
            "type.call-reading",
        ),
        (
            infer::Reason::Mismatch {
                expected: Type::Unit,
                actual: Type::Unit,
                other: Span::default(),
            },
            "type.mismatch",
        ),
        (infer::Reason::Occurs, "type.occurs"),
        (infer::Reason::UnknownFamily, "type.unknown-family"),
        (infer::Reason::NothingPayload, "type.nothing-payload"),
        (
            infer::Reason::OutcomeText { family: Type::Unit },
            "type.outcome-text",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(typing(&reason), expected);
        assert_eq!(reason.entry().code, typing(&reason));
    }
}

#[test]
fn typing_catalog_calls_and_conversion() {
    let cases = [
        (
            infer::Reason::NoField {
                ty: Type::Unit,
                other: Span::default(),
            },
            "type.no-field",
        ),
        (
            infer::Reason::ClaimBlock {
                claim: Type::Unit,
                problem: String::new(),
            },
            "type.claim-block",
        ),
        (
            infer::Reason::MissingClaim {
                ty: Type::Unit,
                claim: Type::Unit,
            },
            "type.missing-claim",
        ),
        (
            infer::Reason::MissingMember {
                ty: Type::Unit,
                name: String::new(),
            },
            "type.missing-member",
        ),
        (
            infer::Reason::NoCommonMeaning { forms: Vec::new() },
            "type.no-common-meaning",
        ),
        (infer::Reason::NotAFunction, "type.not-a-function"),
        (infer::Reason::NotRecord, "type.not-record"),
        (
            infer::Reason::ResourceInFile {
                module: String::new(),
            },
            "type.resource-in-file",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(typing(&reason), expected);
        assert_eq!(reason.entry().code, typing(&reason));
    }
}

#[test]
fn typing_catalog_arguments_and_defaults() {
    let cases = [
        (
            infer::Reason::Conversion {
                source: None,
                target: Type::Unit,
                candidates: Vec::new(),
            },
            "type.conversion",
        ),
        (
            infer::Reason::ConflictingConversion,
            "type.conflicting-conversion",
        ),
        (infer::Reason::ExtraArgument, "type.extra-argument"),
        (infer::Reason::IfWithoutElse, "type.if-without-else"),
        (infer::Reason::LiteralApplied, "type.literal-applied"),
        (infer::Reason::PositionalBool, "type.positional-bool"),
        (infer::Reason::NonBoolChaining, "type.non-bool-chaining"),
        (
            infer::Reason::Default {
                name: String::new(),
                cause: None,
            },
            "type.default",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(typing(&reason), expected);
        assert_eq!(reason.entry().code, typing(&reason));
    }
}

#[test]
fn typing_catalog_outcomes_and_fields() {
    let cases = [
        (
            infer::Reason::DeclarationValue {
                name: String::new(),
                origin: resolve::Origin::This,
                declaration: Span::default(),
            },
            "type.declaration-value",
        ),
        (
            infer::Reason::UnknownSpot {
                name: String::new(),
            },
            "type.unknown-spot",
        ),
        (
            infer::Reason::FlagOperand {
                name: String::new(),
            },
            "type.flag-operand",
        ),
        (
            infer::Reason::DuplicateSupply {
                name: String::new(),
            },
            "type.duplicate-supply",
        ),
        (infer::Reason::FilledSpot, "type.filled-spot"),
        (infer::Reason::OpenSpot, "type.open-spot"),
        (
            infer::Reason::NeedsMaybeOrResult,
            "type.needs-maybe-or-result",
        ),
        (infer::Reason::NeedsOutcome, "type.needs-outcome"),
    ];
    for (reason, expected) in cases {
        assert_eq!(typing(&reason), expected);
        assert_eq!(reason.entry().code, typing(&reason));
    }
}

#[test]
fn typing_catalog_literal_and_payload() {
    let cases = [
        (
            infer::Reason::NotYetChecked {
                form: resolve::Unchecked::Affix,
            },
            "type.not-yet-checked",
        ),
        (infer::Reason::Discarded, "type.discarded"),
        (
            infer::Reason::MissingField {
                name: String::new(),
            },
            "type.missing-field",
        ),
        (infer::Reason::OutOfRange, "type.out-of-range"),
        (infer::Reason::NotExact { ty: Type::Unit }, "type.not-exact"),
        (
            infer::Reason::NoBracketForm { ty: Type::Unit },
            "type.no-bracket-form",
        ),
        (
            infer::Reason::FamilyClash {
                left: Type::Unit,
                right: Type::Unit,
            },
            "type.family-clash",
        ),
        (
            infer::Reason::NoPayload {
                name: String::new(),
            },
            "type.no-payload",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(typing(&reason), expected);
        assert_eq!(reason.entry().code, typing(&reason));
    }
}

#[test]
fn typing_catalog_visibility() {
    let cases = [
        (
            infer::Reason::MissingPayload {
                good: true,
                ty: Type::Unit,
            },
            "type.missing-payload",
        ),
        (
            infer::Reason::Limit {
                message: String::new(),
            },
            "type.limit",
        ),
        (
            infer::Reason::Ambiguous {
                class: String::new(),
            },
            "type.ambiguous",
        ),
        (
            infer::Reason::GenericValue {
                name: String::new(),
            },
            "type.generic-value",
        ),
        (infer::Reason::ImportCycle, "type.import-cycle"),
        (
            infer::Reason::PrivateMember {
                member: String::new(),
            },
            "type.private-member",
        ),
        (
            infer::Reason::PrivateField {
                field: String::new(),
            },
            "type.private-field",
        ),
        (
            infer::Reason::NoConstructor {
                field: String::new(),
            },
            "type.no-constructor",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(typing(&reason), expected);
        assert_eq!(reason.entry().code, typing(&reason));
    }
}

#[test]
fn compile_catalog_covers_current_variants() {
    let cases = [
        (crate::value::Reason::Budget, "check.budget"),
        (crate::value::Reason::DivideByZero, "check.divide-by-zero"),
        (crate::value::Reason::NotFinite, "check.not-finite"),
        (
            crate::value::Reason::NotExact {
                value: String::new(),
                target: String::new(),
            },
            "check.not-exact",
        ),
        (
            crate::value::Reason::Failed {
                entry: 0,
                value: String::new(),
            },
            "check.refuted",
        ),
        (crate::value::Reason::Cast, "check.cast"),
        (crate::value::Reason::Unreachable, "check.unreachable"),
        (
            crate::value::Reason::Host(String::from("host detail")),
            "check.host",
        ),
        (
            crate::value::Reason::Message(String::from("detail")),
            "check.message",
        ),
    ];
    for (reason, expected) in cases {
        assert_eq!(compile(&reason), expected);
        assert_eq!(reason.check_entry().code, compile(&reason));
    }
}

#[test]
fn expected_and_spot_payloads_do_not_change_codes() {
    for expected in [
        syntax::Expected::Expression,
        syntax::Expected::Pattern,
        syntax::Expected::Type,
        syntax::Expected::Name,
        syntax::Expected::UnqualifiedName,
        syntax::Expected::NonnegativeInteger,
        syntax::Expected::LineEnd,
        syntax::Expected::Symbol(crate::token::Symbol::Plus),
    ] {
        assert_eq!(
            syntax(syntax::Reason::Expected(expected)),
            "syntax.expected"
        );
    }
    for problem in [
        crate::decl::SpotProblem::Duplicate(String::from("x")),
        crate::decl::SpotProblem::AmbiguousFlag('x'),
        crate::decl::SpotProblem::SelfNotLast,
    ] {
        assert_eq!(typing(&infer::Reason::Spots { problem }), "type.spots");
    }
}
#[test]
fn wrappers_and_compile_contexts_preserve_source_and_code() {
    let origins = [(resolve::Origin::File(String::from("file")), 1)];
    let sources = Sources {
        texts: &["", ""],
        current: 0,
        origins: &origins,
        current_file: None,
    };
    let syntax = syntax::Error {
        span: Span::default(),
        reason: syntax::Reason::Expected(syntax::Expected::Expression),
    };
    let resolved = resolve::Error {
        span: Span::default(),
        reason: resolve::Reason::UnknownName,
    };
    let typed = infer::Error {
        span: Span::default(),
        reason: infer::Reason::NotAFunction,
    };
    for (error, source, code) in [
        (check::Error::Syntax(syntax.clone()), 0, "syntax.expected"),
        (
            check::Error::Resolve(resolved.clone()),
            0,
            "resolve.unknown-name",
        ),
        (check::Error::Type(typed.clone()), 0, "type.not-a-function"),
        (
            check::Error::File {
                stem: String::from("file"),
                error: syntax,
            },
            1,
            "syntax.expected",
        ),
        (
            check::Error::FileResolve {
                stem: String::from("file"),
                error: resolved,
            },
            1,
            "resolve.unknown-name",
        ),
        (
            check::Error::FileType {
                stem: String::from("file"),
                error: typed,
            },
            1,
            "type.not-a-function",
        ),
    ] {
        let diagnostic = checked(&error, sources).unwrap();
        assert_eq!(diagnostic.code, code);
        assert_eq!(diagnostic.location.source, source);
        assert_eq!(diagnostic.severity, Severity::Error);
    }
    for what in [
        check::Evaluated::Entry {
            limit: String::from("Positive"),
            value: Some(String::from("-1")),
        },
        check::Evaluated::Literal {
            meaning: String::from("Integer"),
        },
        check::Evaluated::Demand,
        check::Evaluated::Sequence {
            meaning: String::from("Vec"),
        },
    ] {
        let error = check::Error::Compile {
            origin: resolve::Origin::This,
            span: Span::default(),
            what,
            reason: crate::value::Reason::Budget,
        };
        assert_eq!(checked(&error, sources).unwrap().code, "check.budget");
        let check::Error::Compile { origin, .. } = &error else {
            unreachable!()
        };
        assert_eq!(*origin, resolve::Origin::This);
        let check::Error::Compile {
            span, what, reason, ..
        } = error
        else {
            unreachable!()
        };
        let foreign = check::Error::Compile {
            origin: resolve::Origin::File(String::from("file")),
            span,
            what,
            reason,
        };
        assert_eq!(checked(&foreign, sources).unwrap().location.source, 1);
    }
}

#[test]
fn related_locations_and_warning_payloads_keep_their_own_messages() {
    let origins = [(resolve::Origin::Host(String::from("host")), 1)];
    let sources = Sources {
        texts: &["value", "declaration"],
        current: 0,
        origins: &origins,
        current_file: None,
    };
    let error = check::Error::Type(infer::Error {
        span: Span { start: 0, end: 5 },
        reason: infer::Reason::DeclarationValue {
            name: String::from("bad"),
            origin: resolve::Origin::Host(String::from("host")),
            declaration: Span { start: 0, end: 11 },
        },
    });
    let diagnostic = checked(&error, sources).unwrap();
    assert_eq!(diagnostic.related[0].location.source, 1);
    assert_eq!(diagnostic.related[0].message, "declared here");
    for style in [
        crate::ast::CallStyle::Space,
        crate::ast::CallStyle::Parenthesized,
    ] {
        let call = crate::typed::Warning {
            span: Span { start: 0, end: 5 },
            style,
        };
        let diagnostic = warning(&call, sources).unwrap();
        assert_eq!(call.entry().code, diagnostic.code);
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.code, "warning.ambiguous-call");
    }
}

#[test]
fn documentation_catalog_covers_current_variants() {
    use crate::documentation::IssueReason;
    for reason in [
        IssueReason::UnknownParameter(String::new()),
        IssueReason::AmbiguousParameter(String::new()),
        IssueReason::MissingParameter(1),
        IssueReason::DuplicateParameter,
        IssueReason::DecreasingDepth,
    ] {
        assert_eq!(
            reason.entry().code,
            super::super::documentation_code(&reason)
        );
    }
}
