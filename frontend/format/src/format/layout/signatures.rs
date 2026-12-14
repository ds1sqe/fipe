//! Signature layout in its aligned, aligned-arrow, compact and shared styles, and the parameter columns the documentation layout reuses.
use super::{apply, column, gap, has_comments, parsed, Edit};
use crate::{
    ast::{self, Arm, ExprKind, ItemKind, Module, TypeKind},
    documentation::ParameterStyle,
    format::{documentation::spelling, markdown, Options, SignatureStyle},
    lex::lex,
    token::{Kind, Span, Symbol},
};
use alloc::{string::String, vec::Vec};

pub(super) fn signatures(
    text: &str,
    options: Options,
) -> Result<String, &'static str> {
    if options.signature == SignatureStyle::Preserve {
        return Ok(String::from(text));
    }
    let module = parsed(text)?;
    let mut edits = Vec::new();
    let mut headers: Vec<_> = module
        .expressions
        .iter()
        .filter_map(|expression| {
            if let ExprKind::Bind {
                annotation: Some(annotation),
                value,
                ..
            } = &expression.kind
            {
                Some((*annotation, *value))
            } else {
                None
            }
        })
        .collect();
    for entry in &module.entries {
        let ast::Entry::Item(item) = entry else {
            continue;
        };
        if let ItemKind::Impl { members, .. } = &item.kind {
            for member in members {
                if let ast::ImplMember::Named {
                    annotation: Some(annotation),
                    value: Some(value),
                    ..
                } = member
                {
                    headers.push((*annotation, *value));
                }
            }
        }
    }
    for (annotation, value) in headers {
        let ExprKind::Arms(arms) = &module.expr(value).unwrap().kind else {
            continue;
        };
        let [arm] = arms.as_slice() else { continue };
        if arm.patterns.is_empty() || arm.guard.is_some() {
            continue;
        }
        let annotation = module.ty(annotation).unwrap();
        signature(text, &module, annotation, arm, options, &mut edits);
    }
    Ok(apply(text, edits))
}

fn signature(
    text: &str,
    module: &ast::Module,
    annotation: &ast::Type,
    arm: &ast::Arm,
    options: Options,
    edits: &mut Vec<Edit>,
) {
    let first = module.pattern(arm.patterns[0]).unwrap().span;
    let last = module.pattern(*arm.patterns.last().unwrap()).unwrap().span;
    let body = module.expr(arm.body).unwrap().span;
    if options.signature == SignatureStyle::Shared {
        shared_signature(text, module, annotation, arm, options, edits);
        return;
    }
    if options.signature == SignatureStyle::Compact {
        compact_signature(text, module, arm, edits);
        return;
    }
    let span = Span {
        start: annotation.span.start,
        end: body.start,
    };
    if has_comments(text, span)
        || text[annotation.span.start..annotation.span.end].contains('\n')
    {
        return;
    }
    let Some(equals) = symbol(
        text,
        Span {
            start: annotation.span.end,
            end: first.start,
        },
        Symbol::Assign,
    )
    .map(|span| span.start) else {
        return;
    };
    let Some(arrow) = symbol(
        text,
        Span {
            start: last.end,
            end: body.start,
        },
        Symbol::FatArrow,
    )
    .map(|span| span.start) else {
        return;
    };
    let Some(positions) = parameter_columns(text, module, annotation, arm)
    else {
        return;
    };
    if column(text, equals) >= options.width {
        return;
    }
    let spans: Vec<_> = arm
        .patterns
        .iter()
        .map(|pattern| module.pattern(*pattern).unwrap().span)
        .collect();
    let ends: Vec<_> = spans
        .iter()
        .zip(&positions)
        .map(|(span, column)| {
            column + text[span.start..span.end].chars().count()
        })
        .collect();
    if ends
        .windows(2)
        .enumerate()
        .any(|(index, pair)| pair[0] >= positions[index + 1])
    {
        return;
    }
    let arrow_column = if options.signature == SignatureStyle::AlignedArrow {
        column(text, equals).saturating_sub(1)
    } else {
        ends[ends.len() - 1] + 1
    };
    if arrow_column <= ends[ends.len() - 1] || arrow_column + 2 > options.width
    {
        return;
    }
    gap(
        text,
        equals + 1,
        first.start,
        &alloc::format!("\n{}", " ".repeat(positions[0])),
        edits,
    );
    for (index, pair) in spans.windows(2).enumerate() {
        gap(
            text,
            pair[0].end,
            pair[1].start,
            &" ".repeat(positions[index + 1] - ends[index]),
            edits,
        );
    }
    gap(
        text,
        last.end,
        arrow,
        &" ".repeat(arrow_column - ends[ends.len() - 1]),
        edits,
    );
}

fn symbol(text: &str, span: Span, symbol: Symbol) -> Option<Span> {
    let token = lex(&text[span.start..span.end])
        .tokens
        .into_iter()
        .rev()
        .find(|token| token.kind == Kind::Symbol(symbol))?;
    Some(Span {
        start: span.start + token.span.start,
        end: span.start + token.span.end,
    })
}

pub(in crate::format) fn parameter_columns(
    text: &str,
    module: &ast::Module,
    annotation: &ast::Type,
    arm: &ast::Arm,
) -> Option<Vec<usize>> {
    let mut ty = match annotation.kind {
        TypeKind::Qualified { ty, .. } => module.ty(ty)?,
        _ => annotation,
    };
    let mut positions = Vec::new();
    for pattern in &arm.patterns {
        let span = module.pattern(*pattern)?.span;
        if text[span.start..span.end].contains('\n') {
            return None;
        }
        let TypeKind::Function { result, .. } = ty.kind else {
            return None;
        };
        positions.push(column(text, ty.span.start));
        ty = module.ty(result)?;
    }
    Some(positions)
}

fn compact_signature(
    text: &str,
    module: &ast::Module,
    arm: &ast::Arm,
    edits: &mut Vec<Edit>,
) {
    let spans: Vec<_> = arm
        .patterns
        .iter()
        .map(|pattern| module.pattern(*pattern).unwrap().span)
        .collect();
    let Some(first) = spans.first() else { return };
    let before = text[..first.start].rfind('=').map(|at| at + 1);
    if let Some(before) = before {
        gap(text, before, first.start, "\n    ", edits);
    }
    for pair in spans.windows(2) {
        gap(text, pair[0].end, pair[1].start, " ", edits);
    }
}

fn shared_types(
    module: &ast::Module,
    annotation: &ast::Type,
    arm: &ast::Arm,
) -> Option<Vec<Span>> {
    let mut ty = annotation;
    let mut types = Vec::new();
    for _ in &arm.patterns {
        let TypeKind::Function { parameter, result } = ty.kind else {
            return None;
        };
        types.push(module.ty(parameter)?.span);
        ty = module.ty(result)?;
    }
    types.push(ty.span);
    Some(types)
}

fn shared_base(text: &str, annotation: &ast::Type) -> usize {
    let before = &text[..annotation.span.start];
    let colon = before.rfind(':').unwrap_or(annotation.span.start);
    let start = text[..colon].rfind('\n').map_or(0, |at| at + 1);
    text[start..colon]
        .chars()
        .take_while(|character| matches!(character, ' ' | '\t'))
        .count()
        + 4
}

pub(in crate::format) fn shared_columns(
    text: &str,
    module: &ast::Module,
    annotation: &ast::Type,
    arm: &ast::Arm,
    width: usize,
) -> Option<Vec<usize>> {
    let types = shared_types(module, annotation, arm)?;
    if types.first()?.start != annotation.span.start
        || types.last()?.end != annotation.span.end
    {
        return None;
    }
    let patterns: Vec<_> = arm
        .patterns
        .iter()
        .map(|pattern| module.pattern(*pattern).unwrap().span)
        .collect();
    if types
        .iter()
        .chain(&patterns)
        .any(|span| text[span.start..span.end].contains('\n'))
    {
        return None;
    }
    let base = shared_base(text, annotation);
    let mut positions = alloc::vec![base];
    for (ty, pattern) in types.iter().zip(&patterns) {
        let step = (text[ty.start..ty.end].chars().count() + 4)
            .max(text[pattern.start..pattern.end].chars().count() + 1);
        positions.push(positions.last()? + step);
    }
    let last_type = types.last()?;
    let mut limit = width.checked_sub(
        positions.last()?
            + text[last_type.start..last_type.end].chars().count()
            + 2,
    )? / patterns.len();
    for (slot, requirement) in shared_requirements(module, arm) {
        let available =
            width.checked_sub(positions.get(slot)? + requirement)?;
        if let Some(padding) = available.checked_div(slot) {
            limit = limit.min(padding);
        }
    }
    for (slot, pattern) in patterns.iter().enumerate() {
        let required = positions[slot]
            + text[pattern.start..pattern.end].chars().count()
            + if slot + 1 == patterns.len() { 3 } else { 0 };
        let available = width.checked_sub(required)?;
        if let Some(padding) = available.checked_div(slot) {
            limit = limit.min(padding);
        }
    }
    for (slot, position) in positions.iter_mut().enumerate() {
        *position += slot * limit;
    }
    Some(positions)
}

fn shared_signature(
    text: &str,
    module: &ast::Module,
    annotation: &ast::Type,
    arm: &ast::Arm,
    options: Options,
    edits: &mut Vec<Edit>,
) {
    let Some(types) = shared_types(module, annotation, arm) else {
        return;
    };
    let Some(positions) =
        shared_columns(text, module, annotation, arm, options.width)
    else {
        return;
    };
    let Some(first) = arm
        .patterns
        .first()
        .and_then(|pattern| module.pattern(*pattern))
    else {
        return;
    };
    let Some(last) = arm
        .patterns
        .last()
        .and_then(|pattern| module.pattern(*pattern))
    else {
        return;
    };
    let body = module.expr(arm.body).unwrap().span;
    let Some(equals) = symbol(
        text,
        Span {
            start: annotation.span.end,
            end: first.span.start,
        },
        Symbol::Assign,
    ) else {
        return;
    };
    let Some(arrow) = symbol(
        text,
        Span {
            start: last.span.end,
            end: body.start,
        },
        Symbol::FatArrow,
    ) else {
        return;
    };
    let Some(colon) = text[..annotation.span.start].rfind(':') else {
        return;
    };
    gap(
        text,
        colon + 1,
        annotation.span.start,
        &alloc::format!("\n{}", " ".repeat(positions[0])),
        edits,
    );
    for (slot, pair) in types.windows(2).enumerate() {
        let Some(operator) = symbol(
            text,
            Span {
                start: pair[0].end,
                end: pair[1].start,
            },
            Symbol::Arrow,
        ) else {
            return;
        };
        gap(text, pair[0].end, operator.start, " ", edits);
        let end = positions[slot]
            + text[pair[0].start..pair[0].end].chars().count()
            + 3;
        gap(
            text,
            operator.end,
            pair[1].start,
            &" ".repeat(positions[slot + 1].saturating_sub(end)),
            edits,
        );
    }
    gap(
        text,
        equals.end,
        first.span.start,
        &alloc::format!("\n{}", " ".repeat(positions[0])),
        edits,
    );
    let spans: Vec<_> = arm
        .patterns
        .iter()
        .map(|pattern| module.pattern(*pattern).unwrap().span)
        .collect();
    for (slot, pair) in spans.windows(2).enumerate() {
        let end =
            positions[slot] + text[pair[0].start..pair[0].end].chars().count();
        gap(
            text,
            pair[0].end,
            pair[1].start,
            &" ".repeat(positions[slot + 1].saturating_sub(end)),
            edits,
        );
    }
    gap(text, last.span.end, arrow.start, " ", edits);
}

fn shared_requirements(module: &Module, arm: &Arm) -> Vec<(usize, usize)> {
    module
        .logical_documentation_blocks()
        .into_iter()
        .filter_map(|block| {
            let parameter = block.parameter.as_ref()?;
            if parameter.arm != Some(arm.span) {
                return None;
            }
            let slot = parameter.slot?;
            let body = markdown::without_examples(&block.text);
            let prefix =
                spelling(module, &block, ParameterStyle::StaircaseNamed)
                    .map_or(0, |name| name.chars().count() + 4);
            Some((slot, markdown::requirement(&body) + prefix))
        })
        .collect()
}
