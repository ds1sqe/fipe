//! Arm header columns for patterns, parameter documentation, guards and arrows.
use super::{line_start, rows, spelling, Edit, Site};
use crate::{
    ast::{Arm, Module},
    documentation::{self, LogicalBlock, ParameterStyle},
    format::{layout, markdown, Options, SignatureStyle},
    lex::{lex, Lexed},
    token::{Keyword, Kind, Span, Symbol},
};
use alloc::{
    string::{String, ToString},
    vec::Vec,
};

pub(super) fn header(
    text: &str,
    lexed: &Lexed,
    module: &Module,
    site: &Site<'_>,
    arm: &Arm,
    parameters: &[&LogicalBlock<'_>],
    options: Options,
) -> Option<Edit> {
    let style = options.docs?;
    let patterns = arm
        .patterns
        .iter()
        .map(|pattern| module.pattern(*pattern).map(|pattern| pattern.span))
        .collect::<Option<Vec<_>>>()?;
    let last = patterns.last()?;
    let body = module.expr(arm.body)?.span;
    let guard = arm
        .guard
        .and_then(|guard| module.expr(guard))
        .map(|guard| guard.span);
    let after = guard.map_or(last.end, |guard| guard.end);
    let after = lexed
        .tokens
        .partition_point(|token| token.span.end <= after);
    let arrow = lexed.tokens[after..]
        .iter()
        .find(|token| {
            token.kind == Kind::Symbol(Symbol::FatArrow)
                && last.end <= token.span.start
                && token.span.end <= body.start
        })?
        .span;
    let beginning = line_start(text, arm.span.start);
    let prefix = &text[beginning..arm.span.start];
    let start = if prefix.trim().is_empty() {
        beginning
    } else {
        arm.span.start
    };
    let range = Span {
        start,
        end: arrow.end,
    };
    let comment = lexed
        .comments
        .partition_point(|comment| comment.end <= range.start);
    if lexed
        .comments
        .get(comment)
        .is_some_and(|comment| comment.start < range.end)
    {
        return None;
    }
    let guard = guard_text(lexed, guard, *last);
    let (positions, arrow_column) =
        columns(text, module, site, arm, &patterns, style, options);
    let mut output = String::new();
    let mut sources = Vec::new();
    let prefix = &text[line_start(text, range.start)..range.start];
    if !prefix.trim().is_empty() {
        output.push('\n');
    }
    if style == ParameterStyle::Beside {
        beside(
            text,
            &patterns,
            &positions,
            parameters,
            options,
            &mut output,
            &mut sources,
        );
    } else {
        if style != ParameterStyle::Entries {
            staircase(module, parameters, &positions, 0, options, &mut output)?;
            output.push('\n');
        }
        pattern_row(text, &patterns, &positions, 0, &mut output, &mut sources);
    }
    tail(
        text,
        guard,
        arrow_column,
        &mut output,
        &mut sources,
        style == ParameterStyle::Beside,
    );
    Some((range, output, sources))
}

fn columns(
    text: &str,
    module: &Module,
    site: &Site<'_>,
    arm: &Arm,
    patterns: &[Span],
    style: ParameterStyle,
    options: Options,
) -> (Vec<usize>, usize) {
    if options.signature == SignatureStyle::Shared {
        if let Some(columns) = shared_header_columns(
            text,
            module,
            site,
            arm,
            patterns,
            options.width,
        ) {
            return columns;
        }
    }
    let base = if options.signature == SignatureStyle::Compact {
        4
    } else {
        layout::column(text, patterns[0].start)
    };
    let base = if text[line_start(text, patterns[0].start)..patterns[0].start]
        .trim()
        .is_empty()
    {
        base.max(4)
    } else {
        4
    };
    let aligned = site
        .annotation
        .and_then(|annotation| module.ty(annotation))
        .filter(|annotation| {
            matches!(
                options.signature,
                SignatureStyle::Aligned | SignatureStyle::AlignedArrow
            ) && site.arms.len() == 1
                && arm.guard.is_none()
                && !text[annotation.span.start..annotation.span.end]
                    .contains('\n')
        })
        .and_then(|annotation| {
            layout::parameter_columns(text, module, annotation, arm)
        });
    let mut positions = Vec::new();
    let mut next = base;
    for pattern in patterns {
        positions.push(next);
        let payload = &text[pattern.start..pattern.end];
        next = if payload.contains('\n') {
            payload.rsplit('\n').next().unwrap().chars().count() + 1
        } else {
            next + payload.chars().count() + 1
        };
    }
    if style == ParameterStyle::Beside {
        positions.fill(base);
    }
    if let Some(aligned) = aligned {
        let fits = patterns.iter().zip(&aligned).enumerate().all(
            |(index, (pattern, column))| {
                let end =
                    column + text[pattern.start..pattern.end].chars().count();
                end < aligned
                    .get(index + 1)
                    .copied()
                    .unwrap_or_else(|| options.width.saturating_sub(2))
            },
        );
        if fits {
            positions = aligned;
        }
    }
    let last = patterns.last().unwrap();
    let end =
        positions.last().unwrap() + text[last.start..last.end].chars().count();
    let arrow = if options.signature == SignatureStyle::AlignedArrow {
        site.annotation
            .and_then(|annotation| module.ty(annotation))
            .and_then(|annotation| {
                lex(&text[annotation.span.end..patterns[0].start])
                    .tokens
                    .into_iter()
                    .find(|token| token.kind == Kind::Symbol(Symbol::Assign))
                    .map(|token| {
                        layout::column(
                            text,
                            annotation.span.end + token.span.start,
                        )
                        .saturating_sub(1)
                    })
            })
            .filter(|column| *column > end && column + 2 <= options.width)
            .unwrap_or(end + 1)
    } else {
        end + 1
    };
    (positions, arrow)
}

fn shared_header_columns(
    text: &str,
    module: &Module,
    site: &Site<'_>,
    arm: &Arm,
    patterns: &[Span],
    width: usize,
) -> Option<(Vec<usize>, usize)> {
    let annotation = module.ty(site.annotation?)?;
    let positions: Vec<_> =
        layout::shared_columns(text, module, annotation, arm, width)?
            .into_iter()
            .take(patterns.len())
            .collect();
    let last = patterns.last()?;
    let end = positions.last()? + text[last.start..last.end].chars().count();
    Some((positions, end + 1))
}

fn pattern_row(
    text: &str,
    patterns: &[Span],
    positions: &[usize],
    initial: usize,
    output: &mut String,
    sources: &mut Vec<(Span, usize)>,
) {
    let mut column = initial;
    for (pattern, target) in patterns.iter().zip(positions) {
        output.push_str(&" ".repeat(target.saturating_sub(column)));
        sources.push((*pattern, output.len()));
        output.push_str(&text[pattern.start..pattern.end]);
        column = target + text[pattern.start..pattern.end].chars().count();
    }
}

fn tail(
    text: &str,
    guard: Option<Span>,
    arrow: usize,
    output: &mut String,
    sources: &mut Vec<(Span, usize)>,
    new_row: bool,
) {
    if new_row {
        output.push('\n');
    }
    if let Some(guard) = guard {
        if !new_row {
            output.push(' ');
        }
        sources.push((guard, output.len()));
        output.push_str(&text[guard.start..guard.end]);
        output.push(' ');
    } else {
        let column = output.rsplit('\n').next().unwrap().chars().count();
        output.push_str(
            &" ".repeat(
                arrow.saturating_sub(column).max(usize::from(!new_row)),
            ),
        );
    }
    output.push_str("=>");
}

fn beside(
    text: &str,
    patterns: &[Span],
    positions: &[usize],
    parameters: &[&LogicalBlock<'_>],
    options: Options,
    output: &mut String,
    sources: &mut Vec<(Span, usize)>,
) {
    let mut column = 0;
    for (slot, (pattern, target)) in patterns.iter().zip(positions).enumerate()
    {
        if slot > 0 {
            output.push('\n');
            column = 0;
        }
        output.push_str(&" ".repeat(target.saturating_sub(column)));
        sources.push((*pattern, output.len()));
        output.push_str(&text[pattern.start..pattern.end]);
        if let Some(block) = parameters
            .iter()
            .find(|block| block.parameter.as_ref().unwrap().slot == Some(slot))
        {
            output.push_str("  ");
            let indent =
                target + text[pattern.start..pattern.end].chars().count() + 2;
            let body = if options.signature == SignatureStyle::Shared {
                markdown::wrap(
                    &markdown::without_examples(&block.text),
                    options.width.saturating_sub(indent),
                    0,
                )
            } else {
                block.text.to_string()
            };
            output.push_str(&rows(&body, indent));
        } else if slot + 1 < patterns.len() {
            // Only a following doc or an explicit join carries a pattern row.
            output.push_str(" \\");
        }
    }
}

fn staircase(
    module: &Module,
    parameters: &[&LogicalBlock<'_>],
    positions: &[usize],
    initial: usize,
    options: Options,
    output: &mut String,
) -> Option<()> {
    let style = options.docs?;
    let shared = options.signature == SignatureStyle::Shared;
    let indent = positions[0].saturating_sub(if shared { 4 } else { 3 });
    for (entry, block) in parameters.iter().enumerate() {
        let slot = block.parameter.as_ref()?.slot?;
        let body = if shared {
            let body = markdown::without_examples(&block.text);
            let prefix = if style == ParameterStyle::StaircaseNamed {
                spelling(module, block, style)?.chars().count() + 4
            } else {
                0
            };
            markdown::wrap(
                &body,
                options.width.saturating_sub(positions[slot]),
                prefix,
            )
        } else {
            block.text.to_string()
        };
        for (row, payload) in body.split('\n').enumerate() {
            let first = entry == 0 && row == 0;
            if !first {
                output.push('\n');
            }
            output.push_str(&" ".repeat(indent.saturating_sub(if first {
                initial
            } else {
                0
            })));
            output.push_str(if shared { "##  " } else { "## " });
            for pair in positions[..=slot].windows(2) {
                output.push('|');
                output.push_str(
                    &" ".repeat(pair[1].saturating_sub(pair[0] + 1).max(1)),
                );
            }
            if style == ParameterStyle::StaircaseNamed && row == 0 {
                output.push_str("- ");
                output.push_str(spelling(module, block, style)?);
                output.push_str(": ");
            } else if payload.starts_with([' ', '\t', '|', '\\'])
                || matches!(
                    documentation::head(payload),
                    Some((documentation::Kind::Parameter(_), _))
                )
            {
                output.push('\\');
            }
            output.push_str(payload);
        }
    }
    Some(())
}

fn guard_text(lexed: &Lexed, guard: Option<Span>, last: Span) -> Option<Span> {
    let guard = guard?;
    let before = lexed
        .tokens
        .partition_point(|token| token.span.end <= guard.start);
    lexed.tokens[..before]
        .iter()
        .rev()
        .find(|token| {
            token.kind == Kind::Kw(Keyword::If) && last.end <= token.span.start
        })
        .map(|token| Span {
            start: token.span.start,
            end: guard.end,
        })
}
