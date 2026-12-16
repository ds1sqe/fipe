mod catalogue;
mod display;

use crate::{resolve::Origin, token::Span, types::Type};
use alloc::{string::String, vec::Vec};

/// A located type error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub span: Span,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    Spots {
        problem: crate::decl::SpotProblem,
    },
    TypeDepth,
    CallReading {
        style: crate::ast::CallStyle,
    },
    /// `actual` at `span` against `expected`, which `other` required.
    Mismatch {
        expected: Type,
        actual: Type,
        other: Span,
    },
    /// A type that would contain itself.
    Occurs,
    /// An outcome bracket or marked operator with no known family.
    UnknownFamily,
    NothingPayload,
    OutcomeText {
        family: Type,
    },
    /// No field or member on `ty`; `other` is the
    /// use that made a scheme's head `ty`, or the dot itself.
    NoField {
        ty: Type,
        other: Span,
    },
    /// The written name takes fewer arguments, whether it names a type
    /// or a claim.
    ///
    /// ```
    /// use fipe_semantic::{infer::Reason, resolve::Origin, types::Type};
    /// let ty = Type::named(Origin::Prelude, "Zero", vec![Type::Unit]);
    /// let reason = Reason::TooManyTypeArguments { ty };
    /// assert_eq!(reason.entry().id, "TYP010");
    /// assert_eq!(reason.to_string(), "Zero<()> has too many type arguments");
    /// ```
    TooManyTypeArguments {
        ty: Type,
    },
    ClaimBlock {
        claim: Type,
        problem: String,
    },
    MissingClaim {
        ty: Type,
        claim: Type,
    },
    MissingMember {
        ty: Type,
        name: String,
    },
    /// No default meaning accepts all the literal forms together.
    NoCommonMeaning {
        forms: Vec<String>,
    },
    NotAFunction,
    /// Record syntax needs a record layout or a sum constructor with fields.
    NotRecord,
    /// A file cannot supply marked resource types, directly or through signatures.
    ResourceInFile {
        module: String,
    },
    Conversion {
        source: Option<Type>,
        target: Type,
        candidates: Vec<Type>,
    },
    ConflictingConversion,
    ExtraArgument,
    /// An `if` without `else` whose body has a value: such an `if` is
    /// `()`.
    IfWithoutElse,
    /// A literal written with operands, as `2 ^ 10`: a literal takes
    /// none; at the first operand.
    LiteralApplied,
    /// A positional operand while a Bool spot is open: positional
    /// operands fill non-Bool spots only.
    PositionalBool,
    NonBoolChaining,
    /// A spot's declared default does not meet its spot; `cause` is the
    /// first error of the default's own typing, none when its names did
    /// not resolve.
    Default {
        name: String,
        cause: Option<alloc::boxed::Box<Self>>,
    },
    DeclarationValue {
        name: String,
        origin: Origin,
        declaration: Span,
    },
    /// A flag naming no spot.
    UnknownSpot {
        name: String,
    },
    /// A valued flag with no operand after it.
    FlagOperand {
        name: String,
    },
    /// A spot supplied twice, by name.
    DuplicateSupply {
        name: String,
    },
    /// A pipe into a stage with no open spot.
    FilledSpot,
    /// A stage on `Maybe`'s miss side with an open spot: `|!` on a
    /// `Maybe` supplies nothing, so its stage must be a value.
    OpenSpot,
    /// `||` or `&&` on `Either` or another non-`Bool` type.
    NeedsMaybeOrResult,
    /// `|:` or `|!` on a type that is no outcome.
    NeedsOutcome,
    /// A type-dependent form reserved for a later minor.
    NotYetChecked {
        form: crate::resolve::Unchecked,
    },
    /// A non-last line of a body whose value is not `()`.
    Discarded,
    /// A record construction without a field that has no default.
    MissingField {
        name: String,
    },
    /// An integer literal outside its type's range.
    OutOfRange,
    /// A literal `ty` cannot hold exactly: a fraction at an integer
    /// place that is no integer, or an integer past a float's precision.
    NotExact {
        ty: Type,
    },
    /// An outcome bracket at a place whose type has no bracket form.
    NoBracketForm {
        ty: Type,
    },
    /// `||` with a right side of another outcome family than the left.
    FamilyClash {
        left: Type,
        right: Type,
    },
    /// A payload pattern on a constructor without fields.
    NoPayload {
        name: String,
    },
    /// `[:]` or `[!]` with no payload where the side carries one.
    MissingPayload {
        good: bool,
        ty: Type,
    },
    /// A refuted limit, or an open entry in a strict session.
    Limit {
        message: String,
    },
    /// An obligation on a variable that left the binding's type.
    Ambiguous {
        class: String,
    },
    /// A binding whose value is no function, generic in a type its
    /// value runs a test on: the value runs once, with no meaning for
    /// that type. An annotation that fixes the type is needed.
    GenericValue {
        name: String,
    },
    /// A value of a file module reached again through its own `use`
    /// lines, which has no type; resolve reports the cycle at its `use`.
    ImportCycle,
    /// `value.a`: a non-`pub` inherent member `a` of the value's type,
    /// declared in another module.
    PrivateMember {
        member: String,
    },
    PrivateField {
        field: String,
    },
    /// A record constructed outside its module while a private field
    /// has no default: the derived constructor does not exist there.
    NoConstructor {
        field: String,
    },
}
