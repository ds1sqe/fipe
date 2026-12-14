//! Text operations copied from `vm/immediate/strings.rs`.
use super::{fail, Faulted, Native};
use fipe_value::value::{text, Prelude, Reason, Value};

pub(super) fn text_conversion(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
) -> Value {
    match native {
        Native::Bytes => text::bytes(&arg(0)),
        Native::Utf8 => text::utf8(&arg(0), prelude),
        Native::Lower => text::lower(&arg(0)),
        Native::Upper => text::upper(&arg(0)),
        _ => unreachable!(),
    }
}

pub(super) fn text_parts(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    match native {
        Native::Lines => Ok(text::lines(&arg(0))),
        Native::Words => Ok(text::words(&arg(0))),
        Native::Split => Ok(text::split(&arg(0), &arg(1))),
        Native::Join => text::join(&arg(0), &arg(1)).map_err(at),
        _ => unreachable!(),
    }
}

pub(super) fn text_search(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
) -> Value {
    match native {
        Native::Contains => prelude.bool(text::contains(&arg(0), &arg(1))),
        Native::StartsWith => prelude.bool(text::starts_with(&arg(0), &arg(1))),
        Native::EndsWith => prelude.bool(text::ends_with(&arg(0), &arg(1))),
        Native::Replace => text::replace(&arg(0), &arg(1), &arg(2)),
        _ => unreachable!(),
    }
}
