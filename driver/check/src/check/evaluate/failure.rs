//! The origin, span and reason of a check error from a compile-time Fault.
use crate::{
    check::{Error, Evaluated},
    hir,
    resolve::Origin,
    token::Span,
    value,
    vm::Fault,
};

/// The check error of a Fault met while settling `what` at `span`. A
/// refuted entry inside the evaluated code is reported against its own
/// limit, a refuted divisor as a division by zero, each at its own place
/// when that lies inside `span`.
pub(super) fn failure(
    unit: &hir::Unit,
    fault: Fault,
    (namespace, span): (usize, Span),
    what: Evaluated,
    origins: &[Origin],
) -> Error {
    let requested = &origins[namespace];
    let actual = &origins[fault.namespace];
    // Accepted Session lines share one source coordinate domain.
    let session_source =
        |origin: &Origin| matches!(origin, Origin::This | Origin::Line(_));
    let foreign = requested != actual
        && !(session_source(requested) && session_source(actual));
    let origin =
        origins[if foreign { fault.namespace } else { namespace }].clone();
    let at = if foreign || crate::token::within(fault.span, span) {
        fault.span
    } else {
        span
    };
    let value::Reason::Failed { entry, value } = &fault.reason else {
        return Error::Compile {
            origin,
            span: if foreign { at } else { span },
            what,
            reason: fault.reason,
        };
    };
    let tables = unit.tables();
    let entry = &tables.entries[*entry];
    if matches!(entry.predicate, hir::Predicate::Nonzero { .. }) {
        return Error::Compile {
            origin,
            span: at,
            what,
            reason: value::Reason::DivideByZero,
        };
    }
    Error::Compile {
        origin,
        span: at,
        what: Evaluated::Entry {
            limit: entry.label.clone(),
            value: Some(value.clone()),
        },
        reason: fault.reason.clone(),
    }
}
