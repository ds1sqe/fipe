use super::{hir, native_members, NativeMembers, Rc, RunBound, RunMeter};
use crate::value::typework;
use crate::vm::natives::CheckedNativeError;
use crate::vm::shape::InvocationShape;

pub fn checked_natives(
    tables: &hir::Tables,
    selected: &[usize],
    meter: Rc<RunMeter>,
) -> Result<Rc<super::Natives>, CheckedNativeError> {
    super::Natives::checked(tables, selected, &typework::Work::bounded(meter))
        .map(Rc::new)
}
/// The checked natives for `selected`, with admission refusals.
pub fn checked_native_table(
    tables: &hir::Tables,
    selected: &[usize],
    meter: &Rc<RunMeter>,
) -> Result<Rc<super::Natives>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    checked_natives(tables, selected, Rc::clone(meter)).map_err(|error| {
        match error {
            CheckedNativeError::InvalidReference(declaration) => {
                RunError::InvalidReference {
                    at: Locator {
                        member: Some(declaration),
                        ..Locator::default()
                    },
                }
            }
            CheckedNativeError::Unknown(declaration) => {
                RunError::IncompatibleIntrinsic {
                    declaration,
                    at: Locator::default(),
                }
            }
            CheckedNativeError::Work(()) => meter.exhausted().map_or_else(
                || RunError::InvalidContract {
                    at: Locator::default(),
                },
                core::convert::Into::into,
            ),
        }
    })
}
/// Whether a Prelude declaration names a checked native. An unknown label
/// or an invalid result meaning is `false`: such a declaration stays
/// uninstalled rather than refusing a run that never selects it.
pub fn has_checked_native(
    tables: &hir::Tables,
    declaration: usize,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    match super::Natives::checked_one(
        tables,
        declaration,
        &typework::Work::bounded(Rc::clone(meter)),
    ) {
        Ok(_) => Ok(true),
        Err(
            CheckedNativeError::InvalidReference(_)
            | CheckedNativeError::Unknown(_),
        ) => Ok(false),
        Err(CheckedNativeError::Work(())) => {
            Err(meter.exhausted().map_or_else(
                || crate::admission::RunError::InvalidContract {
                    at: crate::admission::Locator::default(),
                },
                Into::into,
            ))
        }
    }
}
/// The dispatch members whose rows the VM's walks and `supplied` lookups
/// select by a value's tag (`natives::Members`). Such a walk routes an
/// uninstalled Prelude row of one of them to a run-time fault. The whole
/// struct is destructured, so a new walk member must be named here.
pub fn routed_members(
    tables: &hir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<[Option<usize>; 9], crate::admission::RunError> {
    let super::natives::Members {
        eq,
        cmp,
        show,
        default,
        add,
        zero,
        len,
        read,
        concat,
    } = checked_native_table(tables, &[], meter)?.members;
    Ok([eq, cmp, show, default, add, zero, len, read, concat])
}

/// The labels of the [`routed_members`] a call to `callee` can walk by
/// tag: a derived walk's own member, a native's [`native_members`], and
/// `sort`'s `cmp`. A dispatch call routes its own member, by index.
pub fn walked_labels(
    program: &crate::mir::Program,
    callee: &crate::mir::Callee,
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
) -> Result<&'static [&'static str], crate::admission::RunError> {
    use crate::mir::Callee;
    Ok(match callee {
        Callee::Derived { kind, .. } => match kind {
            hir::Derived::Eq => &["eq"],
            hir::Derived::Cmp => &["cmp"],
            hir::Derived::Show => &["show"],
            hir::Derived::Default => &["default"],
        },
        Callee::Native(declaration) => {
            match native_members(program, *declaration, shape, meter)? {
                NativeMembers::Walk(labels) => labels,
                NativeMembers::Member(member) => member.labels(),
                NativeMembers::Sort => &["cmp"],
                NativeMembers::Read(_) => &["read"],
                // An unmodeled native leaves the graph incomplete.
                NativeMembers::None | NativeMembers::Unmodeled => &[],
            }
        }
        Callee::Body(_)
        | Callee::Host(_)
        | Callee::Dispatch { .. }
        | Callee::Value(_) => &[],
    })
}
/// Replace the installed program's natives with a checked superset table.
pub fn install_native_table(
    machine: &mut super::Machine,
    natives: Rc<super::Natives>,
) {
    if let Some((_, installed)) = &mut machine.natives {
        *installed = natives;
    }
}
/// Rebind the installed program to a checked withdrawal's post-journal
/// tables, then forget the withdrawn line as `Machine::withdraw` does after
/// the ordinary Session rolled its shared tables back.
pub fn withdraw_installed(
    machine: &mut super::Machine,
    tables: Rc<core::cell::RefCell<hir::Tables>>,
    withdrawn: &hir::Withdrawn,
) {
    if let Some(program) = machine.program.as_mut() {
        Rc::make_mut(program).tables = tables;
    }
    machine.withdraw(withdrawn);
}
pub fn install_natives(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    natives: Rc<super::Natives>,
) {
    machine.natives =
        Some((program.tables.borrow().declarations.len(), natives));
}

pub fn checked_prelude(
    tables: &hir::Tables,
    meter: &RunMeter,
) -> Result<Rc<crate::value::Prelude>, RunBound> {
    let work = u64::try_from(tables.meanings.len())
        .ok()
        .and_then(|n| n.checked_mul(16))
        .ok_or(RunBound::Work)?;
    meter.work(work)?;
    meter.nodes(1)?;
    Ok(Rc::new(crate::value::Prelude::new(tables)))
}
pub const fn prelude_indices(
    prelude: &crate::value::Prelude,
) -> [Option<usize>; 16] {
    let crate::value::Prelude {
        bool,
        ordering,
        maybe,
        result,
        either,
        parse_error,
        utf8_error,
        count,
        form,
        integer,
        f32,
        f64,
        string,
        vec,
        deque,
        limit_error,
    } = prelude;
    [
        *bool,
        *ordering,
        *maybe,
        *result,
        *either,
        *parse_error,
        *utf8_error,
        *count,
        *form,
        *integer,
        *f32,
        *f64,
        *string,
        *vec,
        *deque,
        *limit_error,
    ]
}
pub fn install_prelude(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    prelude: Rc<crate::value::Prelude>,
) {
    machine.prelude = Some((program.tables.borrow().meanings.len(), prelude));
}
