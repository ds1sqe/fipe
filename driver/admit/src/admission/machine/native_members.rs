use super::{checked_native, hir, Rc, RunMeter, Type, WalkedMember};
use crate::value::typework::{self, copy_type};
use crate::vm::natives::Callback;
use crate::vm::shape::InvocationShape;

/// The dispatch members a prelude native can hand values to, as the VM's
/// natives call them (`natives::Members` and its readers). The match is
/// exhaustive, so a new native must be classified before it is admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeMembers {
    /// Consults no member.
    None,
    /// Walks its parameters' values, entering written rows of these members.
    Walk(&'static [&'static str]),
    /// `len`, or `concat` of a receiver that is no sequence or text: one
    /// call of this member's row, selected by the receiver (the last
    /// parameter). `len` of an extent reads it directly.
    Member(WalkedMember),
    /// `sort`: orders its keys through `cmp`; the sort callback models it.
    Sort,
    /// `read`: enters the written `read` row of this type, if it has one.
    Read(Type),
    /// A member use the graph does not model.
    Unmodeled,
}

/// Whether `concat`'s receiver (spot 1) is text or a sequence by its type,
/// which `Native::Concat` joins without a member.
fn concat_extent(
    program: &crate::mir::Program,
    shape: &InvocationShape,
) -> bool {
    let tables = program.tables.borrow();
    match shape.parameters().get(1) {
        Some(Type::Array { .. }) => true,
        Some(Type::Meaning { index, .. }) => {
            tables.meanings.get(*index).is_some_and(|meaning| {
                Some(meaning.namespace) == tables.prelude_namespace
                    && matches!(meaning.label.as_str(), "String" | "Vec")
            })
        }
        _ => false,
    }
}

/// Classify a prelude native's member use (see [`NativeMembers`]). `read`
/// reads `T` of the call's `Result<T, ParseError>` as `Native::Read` does:
/// by the prelude for a number, text or collection, else by `T`'s row.
pub fn native_members(
    program: &crate::mir::Program,
    declaration: usize,
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
) -> Result<NativeMembers, crate::admission::RunError> {
    use super::natives::{Native as N, Of};
    Ok(match checked_native(program, declaration, meter)? {
        // walk.rs eq_step; order.rs Count (eq per item).
        N::Eq | N::Count => NativeMembers::Walk(&["eq"]),
        // walk.rs cmp_step.
        N::Cmp => NativeMembers::Walk(&["cmp"]),
        // walk.rs show_step.
        N::Show => NativeMembers::Walk(&["show"]),
        // pending.rs Sum: `add` per pair, `zero` of the result when empty.
        N::Sum => NativeMembers::Walk(&["add", "zero"]),
        // immediate.rs Len: `member_call(len)` off a non-extent.
        N::Len => NativeMembers::Member(WalkedMember::Len),
        // immediate.rs Concat: text or sequence pairs join directly; any
        // other receiver (spot 1) enters `member_call(concat)`.
        N::Concat if concat_extent(program, shape) => NativeMembers::None,
        N::Concat => NativeMembers::Member(WalkedMember::Concat),
        // order.rs Sort: `Walk::cmp` over the keys.
        N::Sort => NativeMembers::Sort,
        // immediate.rs Read: `written_read` when `T` is a program meaning.
        N::Read(_) => {
            let Type::Meaning { arguments, .. } = shape.result() else {
                return Ok(NativeMembers::Unmodeled);
            };
            match arguments.first() {
                None => NativeMembers::None,
                Some(target @ Type::Meaning { .. }) => {
                    match super::natives::of_type(
                        target,
                        &program.tables.borrow(),
                    ) {
                        Of::Other => NativeMembers::Read(
                            copy_type(target, meter)?.0.pop().ok_or_else(
                                || crate::admission::RunError::InvalidReference {
                                    at: crate::admission::Locator::default(),
                                },
                            )?,
                        ),
                        _ => NativeMembers::None,
                    }
                }
                // A parameter or session slot is a meaning only at run time.
                Some(_) => NativeMembers::Unmodeled,
            }
        }
        // immediate.rs: these arms never reach `member_call`, a `Walk` or
        // `written_read`. `Default` is the empty sequence, not `Walk::default`.
        N::Add
        | N::Sub
        | N::Mul
        | N::Div
        | N::Rem
        | N::Not
        | N::Literal(_)
        | N::Zero(_)
        | N::Default(_)
        | N::Round
        | N::Trunc
        | N::Floor
        | N::Ceil
        | N::Sqrt
        | N::Sin
        | N::Cos
        | N::Atan2
        | N::Hypot
        | N::Map
        | N::Pure(_)
        | N::Then
        | N::Empty
        | N::Or
        | N::Fold
        | N::Filter
        | N::First
        | N::Head
        | N::Take
        | N::Fault
        | N::Log
        | N::Sequence
        | N::To
        | N::Try
        | N::Bytes
        | N::Utf8
        | N::Lines
        | N::Words
        | N::Split
        | N::Join
        | N::Lower
        | N::Upper
        | N::Flatten
        | N::Collect
        | N::Drop
        | N::Last
        | N::Nth
        | N::Reverse
        | N::Enumerate
        | N::Zip
        | N::Contains
        | N::StartsWith
        | N::EndsWith
        | N::Replace => NativeMembers::None,
    })
}

/// What a MIR form runs besides its own computation, as the VM executes
/// it (`Machine::statement`, `Machine::assign`, `Machine::terminator`).
/// [`statement_code`] and [`terminator_code`] match every variant with no
/// wildcard, so a new form does not compile until it is classified here.
///
/// Any operand may also read a global no line stored yet, which runs its
/// body (`Machine::step_body`); the graph enters those through
/// `visit_global_entries`, for every form alike.
#[derive(Clone, Copy, Debug)]
pub enum SiteCode<'m> {
    /// Runs no program code.
    Nothing,
    /// A call: the graph's call arm traces it.
    Call,
    /// An `Eval` entry: tests the entry's predicate on the components its
    /// path reaches from `value` (`Machine::enter`). A `Function` entry
    /// only attaches guards; their tests run at the guarded calls.
    Entry {
        entry: usize,
        value: crate::mir::Operand,
    },
    /// A gate pattern or a checked conversion: tests `predicate` on
    /// `value` itself (`Machine::predicate_branch`, `Machine::convert`).
    Test {
        predicate: &'m hir::Predicate,
        value: crate::mir::Operand,
    },
    /// `Admit`: runs the callee's input guards for one supplied spot
    /// (`Machine::admitted_binding`) into the tuple local `dest`.
    Admit { dest: usize },
    /// Code the graph does not model.
    Unmodeled,
}

/// Classify a statement (see [`SiteCode`]).
#[must_use]
pub const fn statement_code(statement: &crate::mir::Statement) -> SiteCode<'_> {
    use crate::mir::{Rvalue, Statement};
    match statement {
        Statement::Assign(dest, rvalue) => match rvalue {
            Rvalue::Admit { .. } => SiteCode::Admit { dest: *dest },
            Rvalue::Convert {
                mode: hir::ConversionMode::Check | hir::ConversionMode::TryCheck,
                predicate,
                value,
            } => SiteCode::Test {
                predicate,
                value: *value,
            },
            // assign.rs `convert`: these modes adapt the value only.
            Rvalue::Convert {
                mode:
                    hir::ConversionMode::Direct
                    | hir::ConversionMode::Wrap
                    | hir::ConversionMode::Unwrap,
                ..
            }
            // Structural: a value built, read or validated (`fits`,
            // `resource`), a closure created with its guards attached but
            // not run, or a cast's row (casts.rs `cast`); a selected reader
            // or shower is a separate call before the cast.
            | Rvalue::Use(_)
            | Rvalue::Construct { .. }
            | Rvalue::Tuple(_)
            | Rvalue::Array(_)
            | Rvalue::Repeat { .. }
            | Rvalue::Field(..)
            | Rvalue::Length(_)
            | Rvalue::Closure { .. }
            | Rvalue::Wrap { .. }
            | Rvalue::Cast { .. }
            | Rvalue::Pack { .. } => SiteCode::Nothing,
            // assign.rs `native_rvalue`: compile emits none, and the
            // checked intrinsic set is selected from traced native calls
            // only, so the graph does not model it.
            Rvalue::Native { .. } => SiteCode::Unmodeled,
        },
        Statement::Enter { entry, value } => SiteCode::Entry {
            entry: *entry,
            value: *value,
        },
        // Paid nodes, a global written, the environment pushed or popped,
        // a line kept for the host.
        Statement::Charge(_)
        | Statement::Store { .. }
        | Statement::Push { .. }
        | Statement::Pop
        | Statement::Line(_) => SiteCode::Nothing,
    }
}

/// Classify a terminator (see [`SiteCode`]).
#[must_use]
pub const fn terminator_code(
    terminator: &crate::mir::Terminator,
) -> SiteCode<'_> {
    use crate::mir::Terminator;
    match terminator {
        Terminator::Test {
            predicate, value, ..
        } => SiteCode::Test {
            predicate,
            value: *value,
        },
        Terminator::Call { .. } => SiteCode::Call,
        // A branch or a return to the frame's continuation.
        Terminator::Goto(_)
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable => SiteCode::Nothing,
    }
}

pub fn native_callback_shape(
    program: &crate::mir::Program,
    shape: &InvocationShape,
    callback: Callback,
    meter: &Rc<RunMeter>,
) -> Result<InvocationShape, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator::default();
    let callable = shape
        .parameters()
        .get(callback.parameter())
        .ok_or(RunError::InvalidContract { at })?;
    InvocationShape::from_callable(
        callable,
        callback.arity(),
        &program.tables.borrow(),
        &typework::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| {
        meter
            .exhausted()
            .map_or(RunError::InvalidContract { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}
