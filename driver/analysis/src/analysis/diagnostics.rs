//! Stable semantic codes and exact source placement, independent of message text.
use super::{Diagnostic, InputError, Related, Severity, Sources};
use crate::{
    ast::{syntax, Module},
    check, infer, resolve,
    token::{lexical, Span},
};
use alloc::{
    collections::BTreeSet,
    string::{String, ToString},
    vec::Vec,
};

const fn lexical(reason: lexical::Reason) -> &'static str {
    match reason {
        lexical::Reason::UnterminatedQuote => "lex.unterminated-quote",
        lexical::Reason::BadEscape => "lex.bad-escape",
        lexical::Reason::InvalidUtf8 => "lex.invalid-utf8",
        lexical::Reason::Stray(_) => "lex.stray",
    }
}

const fn syntax(reason: syntax::Reason) -> &'static str {
    match reason {
        syntax::Reason::Lexical(inner) => lexical(inner),
        syntax::Reason::InvalidTokenStream => "syntax.invalid-token-stream",
        syntax::Reason::Expected(_) => "syntax.expected",
        syntax::Reason::OperatorInArguments => "syntax.operator-in-arguments",
        syntax::Reason::ApplicationInOperator => {
            "syntax.application-in-operator"
        }
        syntax::Reason::ChainedComparison => "syntax.chained-comparison",
        syntax::Reason::FlagValueMustTouch => "syntax.flag-value-must-touch",
        syntax::Reason::ArmsNeedGroup => "syntax.arms-need-group",
        syntax::Reason::MixedArmsAndLines => "syntax.mixed-arms-and-lines",
        syntax::Reason::InvalidRestPattern => "syntax.invalid-rest-pattern",
        syntax::Reason::CommaBeforeLineBreak => {
            "syntax.comma-before-line-break"
        }
        syntax::Reason::NestingLimit => "syntax.nesting-limit",
        syntax::Reason::DepthLimit => "syntax.depth-limit",
        syntax::Reason::BindingValue => "syntax.binding-value",
        syntax::Reason::EitherNot => "syntax.either-not",
        syntax::Reason::UnattachedDoc => "syntax.unattached-doc",
    }
}

const fn resolution(reason: &resolve::Reason) -> &'static str {
    match reason {
        resolve::Reason::DefaultScope => "resolve.default-scope",
        resolve::Reason::SelfDefault => "resolve.self-default",
        resolve::Reason::UnknownName => "resolve.unknown-name",
        resolve::Reason::UnknownNameIn { .. } => "resolve.unknown-name-in",
        resolve::Reason::NoGate { .. } => "resolve.no-gate",
        resolve::Reason::TimingForm => "resolve.timing-form",
        resolve::Reason::UnknownType => "resolve.unknown-type",
        resolve::Reason::CaseRule { .. } => "resolve.case-rule",
        resolve::Reason::Duplicate { .. } => "resolve.duplicate",
        resolve::Reason::DeclarationForm => "resolve.declaration-form",
        resolve::Reason::SelfOutsideBody => "resolve.self-outside-body",
        resolve::Reason::UnknownModule => "resolve.unknown-module",
        resolve::Reason::NotExported => "resolve.not-exported",
        resolve::Reason::UnknownMember => "resolve.unknown-member",
        resolve::Reason::ImplOutsideModule => "resolve.impl-outside-module",
        resolve::Reason::LimitedImpl => "resolve.limited-impl",
        resolve::Reason::UnknownField => "resolve.unknown-field",
        resolve::Reason::PrivateField { .. } => "resolve.private-field",
        resolve::Reason::PrivateMember { .. } => "resolve.private-member",
        resolve::Reason::ImportCycle => "resolve.import-cycle",
        resolve::Reason::NoMain => "resolve.no-main",
        resolve::Reason::NotYetChecked { .. } => "resolve.not-yet-checked",
        resolve::Reason::NumericName { .. } => "resolve.numeric-name",
    }
}

const fn typing(reason: &infer::Reason) -> &'static str {
    match reason {
        infer::Reason::Spots { .. } => "type.spots",
        infer::Reason::TypeDepth => "type.type-depth",
        infer::Reason::CallReading { .. } => "type.call-reading",
        infer::Reason::Mismatch { .. } => "type.mismatch",
        infer::Reason::Occurs => "type.occurs",
        infer::Reason::UnknownFamily => "type.unknown-family",
        infer::Reason::NothingPayload => "type.nothing-payload",
        infer::Reason::OutcomeText { .. } => "type.outcome-text",
        infer::Reason::NoField { .. } => "type.no-field",
        infer::Reason::ClaimBlock { .. } => "type.claim-block",
        infer::Reason::MissingClaim { .. } => "type.missing-claim",
        infer::Reason::MissingMember { .. } => "type.missing-member",
        infer::Reason::NoCommonMeaning { .. } => "type.no-common-meaning",
        infer::Reason::NotAFunction => "type.not-a-function",
        infer::Reason::NotRecord => "type.not-record",
        infer::Reason::ResourceInFile { .. } => "type.resource-in-file",
        infer::Reason::Conversion { .. } => "type.conversion",
        infer::Reason::ConflictingConversion => "type.conflicting-conversion",
        infer::Reason::ExtraArgument => "type.extra-argument",
        infer::Reason::IfWithoutElse => "type.if-without-else",
        infer::Reason::LiteralApplied => "type.literal-applied",
        infer::Reason::PositionalBool => "type.positional-bool",
        infer::Reason::NonBoolChaining => "type.non-bool-chaining",
        infer::Reason::Default { .. } => "type.default",
        infer::Reason::DeclarationValue { .. } => "type.declaration-value",
        infer::Reason::UnknownSpot { .. } => "type.unknown-spot",
        infer::Reason::FlagOperand { .. } => "type.flag-operand",
        infer::Reason::DuplicateSupply { .. } => "type.duplicate-supply",
        infer::Reason::FilledSpot => "type.filled-spot",
        infer::Reason::OpenSpot => "type.open-spot",
        infer::Reason::NeedsMaybeOrResult => "type.needs-maybe-or-result",
        infer::Reason::NeedsOutcome => "type.needs-outcome",
        infer::Reason::NotYetChecked { .. } => "type.not-yet-checked",
        infer::Reason::Discarded => "type.discarded",
        infer::Reason::MissingField { .. } => "type.missing-field",
        infer::Reason::OutOfRange => "type.out-of-range",
        infer::Reason::NotExact { .. } => "type.not-exact",
        infer::Reason::NoBracketForm { .. } => "type.no-bracket-form",
        infer::Reason::FamilyClash { .. } => "type.family-clash",
        infer::Reason::NoPayload { .. } => "type.no-payload",
        infer::Reason::MissingPayload { .. } => "type.missing-payload",
        infer::Reason::Limit { .. } => "type.limit",
        infer::Reason::Ambiguous { .. } => "type.ambiguous",
        infer::Reason::GenericValue { .. } => "type.generic-value",
        infer::Reason::ImportCycle => "type.import-cycle",
        infer::Reason::PrivateMember { .. } => "type.private-member",
        infer::Reason::PrivateField { .. } => "type.private-field",
        infer::Reason::NoConstructor { .. } => "type.no-constructor",
    }
}

const fn compile(reason: &crate::value::Reason) -> &'static str {
    match reason {
        crate::value::Reason::Budget => "check.budget",
        crate::value::Reason::DivideByZero => "check.divide-by-zero",
        crate::value::Reason::NotFinite => "check.not-finite",
        crate::value::Reason::NotExact { .. } => "check.not-exact",
        crate::value::Reason::Failed { .. } => "check.refuted",
        crate::value::Reason::Cast => "check.cast",
        crate::value::Reason::Unreachable => "check.unreachable",
        crate::value::Reason::Host(_) => "check.host",
        crate::value::Reason::Message(_) => "check.message",
    }
}

fn related(
    diagnostic: &mut Diagnostic,
    sources: Sources<'_>,
    origin: &resolve::Origin,
    span: Span,
    message: &str,
) -> Result<(), InputError> {
    let item = Related {
        location: sources.location(origin, span)?,
        message: String::from(message),
    };
    if !diagnostic.related.contains(&item) {
        diagnostic.related.push(item);
    }
    Ok(())
}

pub(super) fn checked(
    error: &check::Error,
    sources: Sources<'_>,
) -> Result<Diagnostic, InputError> {
    let mut origin = resolve::Origin::This;
    let (span, code, message) = match error {
        check::Error::Syntax(error) => {
            (error.span, syntax(error.reason), error.reason.to_string())
        }
        check::Error::Resolve(error) => (
            error.span,
            resolution(&error.reason),
            error.reason.to_string(),
        ),
        check::Error::Type(error) => {
            (error.span, typing(&error.reason), error.reason.to_string())
        }
        check::Error::File { stem, error } => {
            origin = resolve::Origin::File(stem.clone());
            (error.span, syntax(error.reason), error.reason.to_string())
        }
        check::Error::FileResolve { stem, error } => {
            origin = resolve::Origin::File(stem.clone());
            (
                error.span,
                resolution(&error.reason),
                error.reason.to_string(),
            )
        }
        check::Error::FileType { stem, error } => {
            origin = resolve::Origin::File(stem.clone());
            (error.span, typing(&error.reason), error.reason.to_string())
        }
        check::Error::Compile {
            origin: at,
            span,
            what,
            reason,
        } => {
            origin.clone_from(at);
            (*span, compile(reason), what.describe(reason))
        }
    };
    let mut diagnostic = Diagnostic {
        location: sources.location(&origin, span)?,
        code,
        message,
        severity: Severity::Error,
        related: Vec::new(),
    };
    match error {
        check::Error::Resolve(error)
        | check::Error::FileResolve { error, .. } => {
            if let resolve::Reason::Duplicate { first } = &error.reason {
                related(
                    &mut diagnostic,
                    sources,
                    &origin,
                    *first,
                    "declared here",
                )?;
            }
        }
        check::Error::Type(error) | check::Error::FileType { error, .. } => {
            match &error.reason {
                infer::Reason::Mismatch { other, .. }
                | infer::Reason::NoField { other, .. } => {
                    related(
                        &mut diagnostic,
                        sources,
                        &origin,
                        *other,
                        "required here",
                    )?;
                }
                infer::Reason::DeclarationValue {
                    origin,
                    declaration,
                    ..
                } => {
                    related(
                        &mut diagnostic,
                        sources,
                        origin,
                        *declaration,
                        "declared here",
                    )?;
                }
                _ => {}
            }
        }
        _ => {}
    }
    Ok(diagnostic)
}

fn uses(
    module: &Module,
    home: Option<&str>,
    declarations: &crate::decl::Declarations,
    files: &[(String, Module)],
) -> Vec<(String, Span)> {
    resolve::imported_modules(module)
        .into_iter()
        .filter_map(|(root, span)| {
            if !root.starts_with("self.")
                && declarations.get_module(&root).is_some()
            {
                return None;
            }
            resolve::module_key(home, &root)
                .filter(|key| files.iter().any(|(name, _)| name == key))
                .map(|key| (key, span))
        })
        .collect()
}

pub(super) fn imports(
    diagnostic: &mut Diagnostic,
    module: &Module,
    files: &[(String, Module)],
    declarations: &crate::decl::Declarations,
    sources: Sources<'_>,
) -> Result<(), InputError> {
    if diagnostic.location.source == sources.current {
        return Ok(());
    }
    for (stem, span) in uses(module, sources.current_file, declarations, files)
    {
        let mut pending = alloc::vec![stem];
        let mut seen = BTreeSet::new();
        let mut reaches = false;
        while let Some(stem) = pending.pop() {
            if !seen.insert(stem.clone()) {
                continue;
            }
            let Some((_, file)) =
                files.iter().find(|(known, _)| known == &stem)
            else {
                continue;
            };
            if sources.source(&resolve::Origin::File(stem.clone()))?
                == diagnostic.location.source
            {
                reaches = true;
                break;
            }
            pending.extend(
                uses(file, Some(&stem), declarations, files)
                    .into_iter()
                    .map(|(stem, _)| stem),
            );
        }
        if reaches {
            related(
                diagnostic,
                sources,
                &resolve::Origin::This,
                span,
                "imported here",
            )?;
        }
    }
    Ok(())
}

pub(super) fn warning(
    warning: &crate::typed::Warning,
    sources: Sources<'_>,
) -> Result<Diagnostic, InputError> {
    Ok(Diagnostic {
        location: sources.location(&resolve::Origin::This, warning.span)?,
        severity: Severity::Warning,
        code: "warning.ambiguous-call",
        message: String::from(match warning.style {
            crate::ast::CallStyle::Space => {
                "ambiguous call: one tuple argument"
            }
            crate::ast::CallStyle::Parenthesized => {
                "ambiguous call: an argument list"
            }
        }),
        related: Vec::new(),
    })
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod catalog_tests;
