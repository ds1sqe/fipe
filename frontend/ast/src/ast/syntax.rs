#![deny(clippy::wildcard_enum_match_arm)]

use crate::token::{lexical, Span, Symbol};
use core::fmt;
use fipe_base::error::{syn, Entry, Kind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub span: Span,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Lexical(lexical::Reason),
    InvalidTokenStream,
    Expected(Expected),
    OperatorInArguments,
    /// An operand of an operator followed by an argument: an application
    /// used as an operand is grouped.
    ApplicationInOperator,
    ChainedComparison,
    FlagValueMustTouch,
    ArmsNeedGroup,
    MixedArmsAndLines,
    InvalidRestPattern,
    /// A list element ended at a line break that no comma carries over.
    CommaBeforeLineBreak,
    NestingLimit,
    /// An expression deeper than `parse::MAX_DEPTH`.
    DepthLimit,
    /// A second top-level `=`: a binding's value is not a binding.
    BindingValue,
    /// `|!` in a type, where either and not are written `| !`.
    EitherNot,
    /// A definition doc has no eligible owner.
    UnattachedDoc,
}

impl Reason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_ast::ast::syntax::Reason;
    /// assert_eq!(Reason::ChainedComparison.entry().code, "syntax.chained-comparison");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Lexical(inner) => inner.entry(),
            Self::InvalidTokenStream => &syn::INVALID_TOKEN_STREAM,
            Self::Expected(_) => &syn::EXPECTED,
            Self::OperatorInArguments => &syn::OPERATOR_IN_ARGUMENTS,
            Self::ApplicationInOperator => &syn::APPLICATION_IN_OPERATOR,
            Self::ChainedComparison => &syn::CHAINED_COMPARISON,
            Self::FlagValueMustTouch => &syn::FLAG_VALUE_MUST_TOUCH,
            Self::ArmsNeedGroup => &syn::ARMS_NEED_GROUP,
            Self::MixedArmsAndLines => &syn::MIXED_ARMS_AND_LINES,
            Self::InvalidRestPattern => &syn::INVALID_REST_PATTERN,
            Self::CommaBeforeLineBreak => &syn::COMMA_BEFORE_LINE_BREAK,
            Self::NestingLimit => &syn::NESTING_LIMIT,
            Self::DepthLimit => &syn::DEPTH_LIMIT,
            Self::BindingValue => &syn::BINDING_VALUE,
            Self::EitherNot => &syn::EITHER_NOT,
            Self::UnattachedDoc => &syn::UNATTACHED_DOC,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_ast::ast::syntax::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::ChainedComparison.kind(), Kind::Syntax);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expected {
    Expression,
    Pattern,
    Type,
    Name,
    UnqualifiedName,
    NonnegativeInteger,
    LineEnd,
    Symbol(Symbol),
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lexical(reason) => reason.fmt(f),
            Self::InvalidTokenStream => f.write_str("invalid token stream"),
            Self::Expected(expected) => write!(f, "expected {expected}"),
            Self::OperatorInArguments => {
                f.write_str("group an operator expression used as an argument")
            }
            Self::ApplicationInOperator => f.write_str(
                "group an application used as an operand, as `n * (f (n - 1))`",
            ),
            Self::ChainedComparison => f.write_str("group chained comparisons"),
            Self::FlagValueMustTouch => {
                f.write_str("flag, equals and attached value must touch")
            }
            Self::ArmsNeedGroup => f.write_str("bracket the arm function"),
            Self::MixedArmsAndLines => {
                f.write_str("an arm list may contain only arms")
            }
            Self::InvalidRestPattern => {
                f.write_str("record rest must be the final pattern field")
            }
            Self::CommaBeforeLineBreak => {
                f.write_str("expected `,` before the line break")
            }
            Self::NestingLimit => f.write_str("parser nesting limit exceeded"),
            Self::DepthLimit => f.write_str(
                "expression too deep: bind part of it to a name first",
            ),
            Self::BindingValue => {
                f.write_str("a binding's value is not a binding")
            }
            Self::UnattachedDoc => f.write_str("doc has no owner"),
            Self::EitherNot => f.write_str("in a type, write `| !`"),
        }
    }
}

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Expression => f.write_str("an expression"),
            Self::Pattern => f.write_str("a pattern"),
            Self::Type => f.write_str("a type"),
            Self::Name => f.write_str("a name"),
            Self::UnqualifiedName => f.write_str("a name without dots"),
            Self::NonnegativeInteger => f.write_str("a non-negative integer"),
            Self::LineEnd => f.write_str("the end of the line"),
            Self::Symbol(symbol) => symbol.fmt(f),
        }
    }
}
