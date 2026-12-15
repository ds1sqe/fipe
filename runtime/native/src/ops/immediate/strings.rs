//! Text operations copied from `vm/immediate/strings.rs`.
use super::{fail, Faulted};
use fipe_value::value::{text, Prelude, Reason, Value};

pub(super) fn join(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    text::join(&arg(0), &arg(1)).map_err(at)
}

pub(super) fn contains(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
) -> Value {
    prelude.bool(text::contains(&arg(0), &arg(1)))
}

pub(super) fn starts_with(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
) -> Value {
    prelude.bool(text::starts_with(&arg(0), &arg(1)))
}

pub(super) fn ends_with(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
) -> Value {
    prelude.bool(text::ends_with(&arg(0), &arg(1)))
}

pub(super) fn replace(arg: &mut impl FnMut(usize) -> Value) -> Value {
    text::replace(&arg(0), &arg(1), &arg(2))
}
