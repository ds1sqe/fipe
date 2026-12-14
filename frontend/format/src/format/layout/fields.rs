//! Field layout: the fields of a type, a constructor payload or a record aligned in rows by name, colon and value.
use super::{apply, column, gap, indent, parsed, Edit};
use crate::{
    ast::{self, ExprKind, ItemKind, Member},
    format::{FieldStyle, Options},
    lex::lex,
    token::{Kind, Span, Symbol},
};
use alloc::{string::String, vec::Vec};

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

pub(super) fn fields(
    text: &str,
    options: Options,
) -> Result<String, &'static str> {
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
