//! Whitespace-only optional layouts; the caller verifies tokens and parsed syntax. Here: the shared parse and edit helpers, block and arm bodies, and pipes; children: fields and signatures.
use super::{BodyStyle, Layout, Options, PipeStyle};
use crate::{
    ast::{self, ExprKind},
    lex::lex,
    parse::parse,
    token::{Kind, Span, Symbol},
};
use alloc::{string::String, vec::Vec};
use fields::fields;
use fipe_base::error::cli;
use signatures::signatures;
pub(super) use signatures::{parameter_columns, shared_columns};

mod fields;
mod signatures;

type Edit = (usize, usize, String);

pub(super) fn format(text: &str, options: Options) -> Layout<String> {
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

fn indent(text: &str) -> Layout<String> {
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

#[deny(clippy::wildcard_enum_match_arm)]
fn parsed(text: &str) -> Layout<ast::Module> {
    parse(lex(text)).map_err(|_| {
        (
            &cli::FORMAT_LAYOUT,
            "the selected layout cannot preserve this syntax",
        )
    })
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
                block_body(
                    text,
                    module,
                    expression.span,
                    entries,
                    options,
                    edits,
                );
            }
            ExprKind::Arms(arms) => {
                arm_bodies(text, module, arms, options, edits);
            }
            _ => {}
        }
    }
}

fn block_body(
    text: &str,
    module: &ast::Module,
    span: Span,
    entries: &[ast::ExprId],
    options: Options,
    edits: &mut Vec<Edit>,
) {
    let first = module.expr(entries[0]).unwrap().span;
    let last = module.expr(*entries.last().unwrap()).unwrap().span;
    if options.body == BodyStyle::Expanded {
        gap(text, span.start + 1, first.start, "\n", edits);
        gap(text, last.end, span.end - 1, "\n", edits);
    } else if entries.len() == 1
        && inline_width(text, span).is_some_and(|width| width <= options.width)
    {
        gap(text, span.start + 1, first.start, " ", edits);
        gap(text, last.end, span.end - 1, " ", edits);
    }
}

fn arm_bodies(
    text: &str,
    module: &ast::Module,
    arms: &[ast::Arm],
    options: Options,
    edits: &mut Vec<Edit>,
) {
    for arm in arms {
        let body = module.expr(arm.body).unwrap();
        if matches!(body.kind, ExprKind::Block(_)) {
            continue;
        }
        let before = lex(&text[arm.span.start..body.span.start]);
        let arrow = before
            .tokens
            .iter()
            .rev()
            .find(|token| token.kind == Kind::Symbol(Symbol::FatArrow));
        let Some(arrow) = arrow else {
            continue;
        };
        let replacement = if options.body == BodyStyle::Expanded {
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

fn pipe_columns(text: &str, options: Options) -> Layout<String> {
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
