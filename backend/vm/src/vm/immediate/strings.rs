//! Text conversion, splitting, joining and search.
use super::{seq, string, Ctx, Native, Step};
use crate::value::{resource::Values, text, Reason, Value};

pub(super) fn text_conversion(
    native: Native,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Bytes => {
            let size = string(&args.0[0]).len();
            ctx.work.allocation(1, size, size)?;
            done(text::bytes(&args.0[0]))
        }
        Native::Utf8 => {
            let size = seq(&args.0[0])?.len();
            // from_utf8 reuses its byte buffer; either result owns at most two records.
            ctx.work.allocation(3, ctx.work.sum(size, 2)?, size)?;
            done(text::utf8(&args.0[0], prelude))
        }
        Native::Lower | Native::Upper => {
            if ctx.work.is_bounded() {
                let size = string(&args.0[0]).len();
                // Rust's mapping emits at most three four-byte scalars per input scalar.
                // Lowercase sigma additionally scans both surrounding slices.
                let output = ctx.work.product(size, 12)?;
                let scans = if native == Native::Lower {
                    ctx.work.product(size, ctx.work.sum(size, 1)?)?
                } else {
                    size
                };
                ctx.work
                    .allocation(1, output, ctx.work.sum(scans, output)?)?;
            }
            done(if native == Native::Lower {
                text::lower(&args.0[0])
            } else {
                text::upper(&args.0[0])
            })
        }
        _ => unreachable!(),
    }
}

pub(super) fn text_parts(
    native: Native,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Lines | Native::Words | Native::Split => {
            if ctx.work.is_bounded() {
                let size =
                    string(&args.0[usize::from(native == Native::Split)]).len();
                let search = if native == Native::Split {
                    ctx.work.product(
                        ctx.work.sum(size, 1)?,
                        ctx.work.sum(string(&args.0[0]).len(), 1)?,
                    )?
                } else {
                    size
                };
                // Reserve before the discovery traversal as well as before allocation.
                ctx.work.proof(
                    u64::try_from(search).map_err(|_| ctx.work.overflow())?,
                )?;
                let count = match native {
                    Native::Lines => string(&args.0[0]).lines().count(),
                    Native::Words => {
                        string(&args.0[0]).split_whitespace().count()
                    }
                    _ => string(&args.0[1]).split(string(&args.0[0])).count(),
                };
                ctx.work.allocation(
                    ctx.work.sum(count, 1)?,
                    ctx.work.sum(size, count)?,
                    search,
                )?;
            }
            done(match native {
                Native::Lines => text::lines(&args.0[0]),
                Native::Words => text::words(&args.0[0]),
                _ => text::split(&args.0[0], &args.0[1]),
            })
        }
        Native::Join => {
            if ctx.work.is_bounded() {
                let parts = seq(&args.0[1])?;
                ctx.work.proof(
                    u64::try_from(parts.len())
                        .map_err(|_| ctx.work.overflow())?,
                )?;
                let mut size = ctx.work.product(
                    string(&args.0[0]).len(),
                    parts.len().saturating_sub(1),
                )?;
                for part in parts.iter() {
                    size = ctx.work.sum(size, string(part).len())?;
                }
                // The kernel collects borrowed str references before allocating its String.
                ctx.work.allocation(
                    2,
                    ctx.work.sum(parts.len(), size)?,
                    ctx.work.sum(parts.len(), size)?,
                )?;
            }
            done(text::join(&args.0[0], &args.0[1])?)
        }
        _ => unreachable!(),
    }
}

pub(super) fn text_search(
    native: Native,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Contains | Native::StartsWith | Native::EndsWith => {
            if ctx.work.is_bounded() {
                let needle = string(&args.0[0]).len();
                let size = string(&args.0[1]).len();
                let scans = if native == Native::Contains {
                    ctx.work.product(
                        ctx.work.sum(size, 1)?,
                        ctx.work.sum(needle, 1)?,
                    )?
                } else {
                    needle.min(size)
                };
                ctx.work.allocation(1, 0, scans)?;
            }
            done(prelude.bool(match native {
                Native::Contains => text::contains(&args.0[0], &args.0[1]),
                Native::StartsWith => text::starts_with(&args.0[0], &args.0[1]),
                _ => text::ends_with(&args.0[0], &args.0[1]),
            }))
        }
        Native::Replace => {
            if ctx.work.is_bounded() {
                let size = string(&args.0[2]).len();
                let output = ctx.work.sum(
                    size,
                    ctx.work.product(
                        ctx.work.sum(size, 1)?,
                        string(&args.0[1]).len(),
                    )?,
                )?;
                let scans = ctx.work.product(
                    ctx.work.sum(size, 1)?,
                    ctx.work.sum(string(&args.0[0]).len(), 1)?,
                )?;
                ctx.work
                    .allocation(1, output, ctx.work.sum(scans, output)?)?;
            }
            done(text::replace(&args.0[0], &args.0[1], &args.0[2]))
        }
        _ => unreachable!(),
    }
}
