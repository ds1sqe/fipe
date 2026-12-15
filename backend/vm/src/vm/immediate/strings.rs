//! Text conversion, splitting, joining and search.
use super::{seq, string, Ctx, Step};
use crate::value::{resource::Values, text, Reason};

pub(super) fn bytes(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let size = string(&args.0[0]).len();
    ctx.work.allocation(1, size, size)?;
    Ok(Step::Done(text::bytes(&args.0[0])))
}

pub(super) fn utf8(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let size = seq(&args.0[0])?.len();
    // from_utf8 reuses its byte buffer; either result owns at most two records.
    ctx.work.allocation(3, ctx.work.sum(size, 2)?, size)?;
    Ok(Step::Done(text::utf8(&args.0[0], ctx.prelude)))
}

#[derive(Clone, Copy)]
pub(super) enum Case {
    Lower,
    Upper,
}

pub(super) fn case(
    op: Case,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    if ctx.work.is_bounded() {
        let size = string(&args.0[0]).len();
        // Rust's mapping emits at most three four-byte scalars per input scalar.
        // Lowercase sigma additionally scans both surrounding slices.
        let output = ctx.work.product(size, 12)?;
        let scans = match op {
            Case::Lower => ctx.work.product(size, ctx.work.sum(size, 1)?)?,
            Case::Upper => size,
        };
        ctx.work
            .allocation(1, output, ctx.work.sum(scans, output)?)?;
    }
    Ok(Step::Done(match op {
        Case::Lower => text::lower(&args.0[0]),
        Case::Upper => text::upper(&args.0[0]),
    }))
}

#[derive(Clone, Copy)]
pub(super) enum Parts {
    Lines,
    Words,
    Split,
}

pub(super) fn parts(
    op: Parts,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    if ctx.work.is_bounded() {
        let size =
            string(&args.0[usize::from(matches!(op, Parts::Split))]).len();
        let search = match op {
            Parts::Split => ctx.work.product(
                ctx.work.sum(size, 1)?,
                ctx.work.sum(string(&args.0[0]).len(), 1)?,
            )?,
            Parts::Lines | Parts::Words => size,
        };
        // Reserve before the discovery traversal as well as before allocation.
        ctx.work
            .proof(u64::try_from(search).map_err(|_| ctx.work.overflow())?)?;
        let count = match op {
            Parts::Lines => string(&args.0[0]).lines().count(),
            Parts::Words => string(&args.0[0]).split_whitespace().count(),
            Parts::Split => {
                string(&args.0[1]).split(string(&args.0[0])).count()
            }
        };
        ctx.work.allocation(
            ctx.work.sum(count, 1)?,
            ctx.work.sum(size, count)?,
            search,
        )?;
    }
    Ok(Step::Done(match op {
        Parts::Lines => text::lines(&args.0[0]),
        Parts::Words => text::words(&args.0[0]),
        Parts::Split => text::split(&args.0[0], &args.0[1]),
    }))
}

pub(super) fn join(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    if ctx.work.is_bounded() {
        let parts = seq(&args.0[1])?;
        ctx.work.proof(
            u64::try_from(parts.len()).map_err(|_| ctx.work.overflow())?,
        )?;
        let mut size = ctx
            .work
            .product(string(&args.0[0]).len(), parts.len().saturating_sub(1))?;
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
    Ok(Step::Done(text::join(&args.0[0], &args.0[1])?))
}

#[derive(Clone, Copy)]
pub(super) enum Search {
    Contains,
    StartsWith,
    EndsWith,
}

pub(super) fn search(
    op: Search,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    if ctx.work.is_bounded() {
        let needle = string(&args.0[0]).len();
        let size = string(&args.0[1]).len();
        let scans = match op {
            Search::Contains => ctx
                .work
                .product(ctx.work.sum(size, 1)?, ctx.work.sum(needle, 1)?)?,
            Search::StartsWith | Search::EndsWith => needle.min(size),
        };
        ctx.work.allocation(1, 0, scans)?;
    }
    Ok(Step::Done(ctx.prelude.bool(match op {
        Search::Contains => text::contains(&args.0[0], &args.0[1]),
        Search::StartsWith => text::starts_with(&args.0[0], &args.0[1]),
        Search::EndsWith => text::ends_with(&args.0[0], &args.0[1]),
    })))
}

pub(super) fn replace(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    if ctx.work.is_bounded() {
        let size = string(&args.0[2]).len();
        let output = ctx.work.sum(
            size,
            ctx.work
                .product(ctx.work.sum(size, 1)?, string(&args.0[1]).len())?,
        )?;
        let scans = ctx.work.product(
            ctx.work.sum(size, 1)?,
            ctx.work.sum(string(&args.0[0]).len(), 1)?,
        )?;
        ctx.work
            .allocation(1, output, ctx.work.sum(scans, output)?)?;
    }
    Ok(Step::Done(text::replace(
        &args.0[0], &args.0[1], &args.0[2],
    )))
}
