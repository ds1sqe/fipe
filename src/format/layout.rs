//! Whitespace-only optional layouts; the caller verifies tokens and parsed syntax.
use super::{BodyStyle, FieldStyle, Options, PipeStyle, SignatureStyle};
use crate::{
    ast::{self, ExprKind, ItemKind, Member, TypeKind},
    lex::lex,
    parse::parse,
    token::{Kind, Span, Symbol},
};
use alloc::{string::String, vec::Vec};

type Edit = (usize, usize, String);

pub(super) fn format(
    text: &str,
    options: Options,
) -> Result<String, &'static str> {
    let module = parsed(text)?;
    let mut edits = Vec::new();
    bodies(text, &module, options, &mut edits);
    pipes(text, &module, options, &mut edits);
    let text = apply(text, edits);
    let text = indent(&text)?;
    let text = fields(&text, options)?;
    let text = signatures(&text, options)?;
    pipe_columns(&text, options)
}

fn indent(text: &str) -> Result<String, &'static str> {
    let module = parsed(text)?;
    let bodies: Vec<_> = module
        .expressions
        .iter()
        .filter_map(|expression| {
            if let ExprKind::Arms(arms) = &expression.kind {
                Some(arms)
            } else {
                None
            }
        })
        .flatten()
        .filter_map(|arm| {
            let body = module.expr(arm.body)?;
            let start =
                text[..body.span.start].rfind('\n').map_or(0, |at| at + 1);
            (!matches!(body.kind, ExprKind::Block(_))
                && text[start..body.span.start].trim().is_empty())
            .then_some(body.span)
        })
        .collect();
    Ok(super::lines(text, &super::items(&lex(text)), &bodies))
}

fn parsed(text: &str) -> Result<ast::Module, &'static str> {
    parse(lex(text))
        .map_err(|_| "the selected layout cannot preserve this syntax")
}

fn apply(text: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|edit| (edit.0, edit.1));
    let mut output = String::with_capacity(text.len());
    let mut end = 0;
    for (start, stop, replacement) in edits {
        if start < end {
            continue;
        }
        output.push_str(&text[end..start]);
        output.push_str(&replacement);
        end = stop;
    }
    output.push_str(&text[end..]);
    output
}

fn gap(
    text: &str,
    start: usize,
    end: usize,
    replacement: &str,
    edits: &mut Vec<Edit>,
) {
    if start <= end && text[start..end].chars().all(char::is_whitespace) {
        edits.push((start, end, String::from(replacement)));
    }
}

fn has_comments(text: &str, span: Span) -> bool {
    let lexed = lex(&text[span.start..span.end]);
    !lexed.comments.is_empty()
        || lexed
            .tokens
            .iter()
            .any(|token| matches!(token.kind, Kind::Doc(_)))
}

fn bodies(
    text: &str,
    module: &ast::Module,
    options: Options,
    edits: &mut Vec<Edit>,
) {
    if options.body == BodyStyle::Preserve {
        return;
    }
    for expression in &module.expressions {
        match &expression.kind {
            ExprKind::Block(entries)
                if !entries.is_empty()
                    && !has_comments(text, expression.span) =>
            {
                let first = module.expr(entries[0]).unwrap().span;
                let last = module.expr(*entries.last().unwrap()).unwrap().span;
                if options.body == BodyStyle::Expanded {
                    gap(
                        text,
                        expression.span.start + 1,
                        first.start,
                        "\n",
                        edits,
                    );
                    gap(text, last.end, expression.span.end - 1, "\n", edits);
                } else if entries.len() == 1
                    && inline_width(text, expression.span)
                        .is_some_and(|width| width <= options.width)
                {
                    gap(
                        text,
                        expression.span.start + 1,
                        first.start,
                        " ",
                        edits,
                    );
                    gap(text, last.end, expression.span.end - 1, " ", edits);
                }
            }
            ExprKind::Arms(arms) => {
                for arm in arms {
                    let body = module.expr(arm.body).unwrap();
                    if matches!(body.kind, ExprKind::Block(_)) {
                        continue;
                    }
                    let before = lex(&text[arm.span.start..body.span.start]);
                    let arrow = before.tokens.iter().rev().find(|token| {
                        token.kind == Kind::Symbol(Symbol::FatArrow)
                    });
                    if let Some(arrow) = arrow {
                        let replacement = if options.body == BodyStyle::Expanded
                        {
                            "\n"
                        } else {
                            " "
                        };
                        gap(
                            text,
                            arm.span.start + arrow.span.end,
                            body.span.start,
                            replacement,
                            edits,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn input(module: &ast::Module, mut id: ast::ExprId) -> Span {
    while let ExprKind::Pipe { left, .. } = &module.expr(id).unwrap().kind {
        id = *left;
    }
    module.expr(id).unwrap().span
}

fn pipes(
    text: &str,
    module: &ast::Module,
    options: Options,
    edits: &mut Vec<Edit>,
) {
    if options.pipes == PipeStyle::Preserve {
        return;
    }
    for expression in &module.expressions {
        let ExprKind::Pipe {
            left,
            right,
            operator,
            ..
        } = &expression.kind
        else {
            continue;
        };
        let left_span = module.expr(*left).unwrap().span;
        let right_span = module.expr(*right).unwrap().span;
        let replacement = if options.pipes == PipeStyle::Inline {
            if inline_width(text, expression.span)
                .is_none_or(|width| width > options.width)
                || text[right_span.start..right_span.end].contains('\n')
            {
                continue;
            }
            " "
        } else {
            "\n"
        };
        gap(text, left_span.end, operator.start, replacement, edits);
        gap(text, operator.end, right_span.start, " ", edits);
    }
}

pub(super) fn column(text: &str, at: usize) -> usize {
    let start = text[..at].rfind('\n').map_or(0, |at| at + 1);
    text[start..at].chars().count()
}

fn pipe_columns(text: &str, options: Options) -> Result<String, &'static str> {
    if !matches!(options.pipes, PipeStyle::Aligned | PipeStyle::Indented) {
        return Ok(String::from(text));
    }
    let module = parsed(text)?;
    let mut edits = Vec::new();
    for expression in &module.expressions {
        let ExprKind::Pipe { left, operator, .. } = &expression.kind else {
            continue;
        };
        let start = text[..operator.start].rfind('\n').map_or(0, |at| at + 1);
        if !text[start..operator.start].chars().all(char::is_whitespace) {
            continue;
        }
        let column = column(text, input(&module, *left).start)
            + if options.pipes == PipeStyle::Indented {
                4
            } else {
                0
            };
        if column < options.width {
            gap(text, start, operator.start, &" ".repeat(column), &mut edits);
        }
    }
    Ok(apply(text, edits))
}

fn inline_width(text: &str, span: Span) -> Option<usize> {
    let source = &text[span.start..span.end];
    let lexed = lex(source);
    let tokens: Vec<_> = lexed
        .tokens
        .iter()
        .filter(|token| !matches!(token.kind, Kind::Newline | Kind::Eof))
        .collect();
    if !lexed.comments.is_empty()
        || tokens.iter().any(|token| {
            source[token.span.start..token.span.end].contains('\n')
        })
    {
        return None;
    }
    Some(
        tokens
            .iter()
            .map(|token| token.span.end - token.span.start)
            .sum::<usize>()
            + tokens.len().saturating_sub(1),
    )
}

#[derive(Clone, Copy)]
struct Field {
    start: usize,
    name: Span,
    end: usize,
}

fn groups(module: &ast::Module) -> Vec<Vec<Field>> {
    let mut groups = Vec::new();
    for entry in &module.entries {
        let ast::Entry::Item(item) = entry else {
            continue;
        };
        let ItemKind::Type {
            members: Some(members),
            ..
        } = &item.kind
        else {
            continue;
        };
        let mut fields = Vec::new();
        for member in members {
            match member {
                Member::Field(field) => fields.push(declared(field)),
                Member::Constructor {
                    fields: payload, ..
                } => {
                    if !fields.is_empty() {
                        groups.push(core::mem::take(&mut fields));
                    }
                    groups.push(payload.iter().map(declared).collect());
                }
            }
        }
        if !fields.is_empty() {
            groups.push(fields);
        }
    }
    for expression in &module.expressions {
        if let ExprKind::Record { fields, .. } = &expression.kind {
            groups.push(
                fields
                    .iter()
                    .map(|field| Field {
                        start: field.span.start,
                        name: field.name.span,
                        end: field.span.end,
                    })
                    .collect(),
            );
        }
    }
    groups
}

const fn declared(field: &ast::Field) -> Field {
    Field {
        start: field.span.start,
        name: field.name.span,
        end: field.span.end,
    }
}

fn fields(text: &str, options: Options) -> Result<String, &'static str> {
    if options.fields == FieldStyle::Preserve {
        return Ok(String::from(text));
    }
    let module = parsed(text)?;
    let lexed = lex(text);
    let mut edits = Vec::new();
    for group in groups(&module).iter().filter(|group| group.len() > 1) {
        let first = group[0];
        let last = group[group.len() - 1];
        let before = lexed
            .tokens
            .partition_point(|token| token.span.end <= first.start);
        if let Some(open) = lexed.tokens[..before].iter().rev().find(|token| {
            matches!(token.kind, Kind::Symbol(Symbol::LBrace | Symbol::LParen))
        }) {
            gap(text, open.span.end, first.start, "\n", &mut edits);
        }
        for pair in group.windows(2) {
            let start = lexed
                .tokens
                .partition_point(|token| token.span.start < pair[0].end);
            let end = lexed
                .tokens
                .partition_point(|token| token.span.end <= pair[1].start);
            if let Some(comma) = lexed.tokens[start..end]
                .iter()
                .find(|token| token.kind == Kind::Symbol(Symbol::Comma))
            {
                let end = pair[1].start;
                let separator = "\n".repeat(
                    text[comma.span.end..end].matches('\n').count().max(1),
                );
                gap(text, comma.span.end, end, &separator, &mut edits);
            }
        }
        let after = lexed
            .tokens
            .partition_point(|token| token.span.start < last.end);
        if let Some(close) = lexed.tokens[after..].iter().find(|token| {
            matches!(token.kind, Kind::Symbol(Symbol::RBrace | Symbol::RParen))
        }) {
            let end = lexed
                .tokens
                .partition_point(|token| token.span.end <= close.span.start);
            let start = lexed.tokens[after..end]
                .iter()
                .rfind(|token| token.kind == Kind::Symbol(Symbol::Comma))
                .map_or(last.end, |comma| comma.span.end);
            gap(text, start, close.span.start, "\n", &mut edits);
        }
    }
    let text = indent(&apply(text, edits))?;
    let module = parsed(&text)?;
    let mut edits = Vec::new();
    for group in groups(&module) {
        let mut rows = Vec::new();
        for field in group {
            let row = field_row(&text, field);
            let boundary = rows.last().is_some_and(|previous: &Row| {
                let gap = &text[previous.end..field.start];
                gap.matches('\n').count() > 1 || gap.contains('#')
            });
            if boundary || row.is_none() {
                align_rows(&text, &rows, options, &mut edits);
                rows.clear();
            }
            if let Some(row) = row {
                rows.push(row);
            }
        }
        align_rows(&text, &rows, options, &mut edits);
    }
    Ok(apply(&text, edits))
}

struct Row {
    start: usize,
    name: usize,
    colon: usize,
    value: usize,
    end: usize,
}

fn field_row(text: &str, field: Field) -> Option<Row> {
    let start = text[..field.start].rfind('\n').map_or(0, |at| at + 1);
    if !text[start..field.start].trim().is_empty()
        || text[field.start..field.end].contains('\n')
    {
        return None;
    }
    let between = &text[field.name.end..field.end];
    let colon = between.find(':')? + field.name.end + 1;
    if !text[field.name.end..colon - 1].trim().is_empty() {
        return None;
    }
    let value = text[colon..field.end]
        .find(|character: char| !character.is_whitespace())?
        + colon;
    Some(Row {
        start,
        name: field.start,
        colon,
        value,
        end: field.end,
    })
}

fn align_rows(
    text: &str,
    rows: &[Row],
    options: Options,
    edits: &mut Vec<Edit>,
) {
    if rows.len() < 2 {
        return;
    }
    let left = rows
        .iter()
        .map(|row| text[row.name..row.colon].chars().count())
        .max()
        .unwrap();
    let right = rows
        .iter()
        .map(|row| text[row.value..row.end].chars().count())
        .max()
        .unwrap();
    let base = column(text, rows[0].name);
    if base + left + right + 1 > options.width {
        return;
    }
    for row in rows {
        let lhs = text[row.name..row.colon].chars().count();
        let rhs = text[row.value..row.end].chars().count();
        let (before, after) = match options.fields {
            FieldStyle::NameEnd => (left - lhs, 1),
            FieldStyle::ValueStart => (0, left - lhs + 1),
            FieldStyle::ValueEnd => (0, left - lhs + right - rhs + 1),
            FieldStyle::Preserve => return,
        };
        gap(text, row.start, row.name, &" ".repeat(base + before), edits);
        gap(text, row.colon, row.value, &" ".repeat(after), edits);
    }
}

fn signatures(text: &str, options: Options) -> Result<String, &'static str> {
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

pub(super) fn parameter_columns(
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
