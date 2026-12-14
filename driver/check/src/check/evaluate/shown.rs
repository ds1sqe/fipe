//! A value in the language's spelling, charged to the checked meter.
use super::Checked;
use crate::{
    hir,
    token::Span,
    value::{self, Value},
};
use alloc::string::String;

pub(super) fn rendered(
    value: &Value,
    tables: &hir::Tables,
    meter: Option<&crate::meter::RunMeter>,
) -> Result<String, crate::meter::PrepareError> {
    let Some(meter) = meter else {
        return Ok(value::structural::show(value, tables));
    };
    value::structural::show_with(value, tables, &mut |amount| {
        meter.reserve(amount).map_err(|_| value::Reason::Budget)
    })
    .map_err(|_| {
        meter.exhausted().map_or_else(
            || crate::meter::PrepareError::InvalidSource {
                site: Span::default(),
            },
            |bound| crate::meter::PrepareError::LimitExceeded { bound },
        )
    })
}
pub(super) fn shown(
    value: &Value,
    tables: &hir::Tables,
    checked: Option<Checked<'_>>,
) -> String {
    match rendered(
        value,
        tables,
        checked.map(|checked| checked.context.meter()),
    ) {
        Ok(shown) => shown,
        Err(error) => {
            checked
                .expect("only checked rendering refuses")
                .context
                .failed(error);
            String::new()
        }
    }
}
