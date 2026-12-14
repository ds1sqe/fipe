//! A command's labeled spots, for hover, signature help and flags.

use fipe_ast::ast::{Entry, ExprKind, Module, PatternKind};
use fipe_base::token::{Kind as Token, Symbol};
use fipe_lex::lex::lex;
use fipe_semantic::decl::{self, Kind as Declared, Namespace};

use crate::analysis::Analysis;
use crate::loader::Host;

/// What hovering a flag at `offset` shows: the spot it names, or for a
/// chained flag the Bool spots its letters expand to (`-lr`), each with
/// its type and its doc line when the declaration has one.
#[must_use]
fn hovered_spots(
    analysis: &Analysis,
    host: &Host,
    offset: usize,
) -> Option<Vec<Spot>> {
    let text = analysis.text.as_str();
    let lexed = lex(text);
    let token = lexed.tokens.iter().find(|token| {
        token.span.start <= offset
            && offset <= token.span.end
            && matches!(token.kind, Token::Flag(_))
    })?;
    let Token::Flag(written) = &token.kind else {
        return None;
    };
    let label = written.trim_start_matches('-').split('=').next()?;
    let line_start =
        text[..token.span.start].rfind('\n').map_or(0, |at| at + 1);
    let command = command(&text[line_start..token.span.start])?;
    let spots = spot_details(analysis, host, &command);
    let named: Vec<&Spot> = match spots.iter().find(|spot| spot.label == label)
    {
        Some(spot) => vec![spot],
        // A chained flag: each letter the one Bool spot it starts.
        None => label
            .chars()
            .map(|letter| {
                let mut bools = spots.iter().filter(|spot| {
                    spot.ty == "Bool" && spot.label.starts_with(letter)
                });
                match (bools.next(), bools.next()) {
                    (Some(spot), None) => Some(spot),
                    _ => None,
                }
            })
            .collect::<Option<Vec<_>>>()?,
    };
    (!named.is_empty()).then(|| named.into_iter().cloned().collect())
}

/// The legacy plain-text flag card, including each parameter's documentation.
#[must_use]
pub fn spot_hover(
    analysis: &Analysis,
    host: &Host,
    offset: usize,
) -> Option<String> {
    Some(
        hovered_spots(analysis, host, offset)?
            .into_iter()
            .map(|spot| {
                let head = format!("{}: {}", spot.label, spot.ty);
                spot.doc.map_or_else(
                    || head.clone(),
                    |doc| format!("{head}\n{}", doc.text),
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

pub fn spot_hover_content(
    analysis: &Analysis,
    host: &Host,
    offset: usize,
) -> Option<Vec<crate::hover::Content>> {
    Some(
        hovered_spots(analysis, host, offset)?
            .into_iter()
            .map(|spot| crate::hover::Content {
                code: format!("{}: {}", spot.label, spot.ty),
                doc: spot.doc,
            })
            .collect(),
    )
}

/// A labeled spot: its label, type and mapped Markdown.
#[derive(Clone)]
pub(super) struct Spot {
    pub(super) label: String,
    pub(super) ty: String,
    pub(super) doc: Option<crate::hover::Documentation>,
}

/// The labeled spots of `command`, with their types and doc lines.
pub(super) fn spot_details(
    analysis: &Analysis,
    host: &Host,
    command: &[String],
) -> Vec<Spot> {
    let declared = |namespace: &Namespace,
                    text: &str,
                    name: &str,
                    source: crate::analysis::Source| {
        let value = namespace.value(name)?;
        let Declared::Function { spots, .. } = namespace.signature(name)?
        else {
            return None;
        };
        let documentation =
            analysis.documentation_at(host, &source, value.span.start);
        Some(
            spots
                .iter()
                .enumerate()
                .filter_map(|(slot, spot)| {
                    let label = spot.name.clone()?;
                    let span = namespace.module.ty(spot.ty)?.span;
                    let ty = text.get(span.start..span.end)?.trim().to_string();
                    let doc = documentation.as_ref().and_then(|doc| {
                        doc.parameter_at(slot).or_else(|| doc.parameter(&label))
                    });
                    Some(Spot { label, ty, doc })
                })
                .collect::<Vec<_>>(),
        )
    };
    let found = match command {
        [name] => host
            .declarations
            .commands
            .as_ref()
            .and_then(|commands| {
                declared(
                    commands,
                    host.source("commands")?.1,
                    name,
                    crate::analysis::Source::Host("commands".into()),
                )
            })
            .or_else(|| {
                declared(
                    &host.declarations.prelude,
                    decl::prelude_source(),
                    name,
                    crate::analysis::Source::Prelude,
                )
            })
            .or_else(|| document_spots_typed(analysis, host, name)),
        [module, name] => {
            host.declarations.get_module(module).and_then(|namespace| {
                declared(
                    namespace,
                    host.source(module)?.1,
                    name,
                    crate::analysis::Source::Host(module.clone()),
                )
            })
        }
        _ => None,
    };
    found.unwrap_or_default()
}

/// The spots of a function the document binds, typed as its inference
/// gives them.
fn document_spots_typed(
    analysis: &Analysis,
    host: &Host,
    name: &str,
) -> Option<Vec<Spot>> {
    let module = &analysis.module;
    for entry in &module.entries {
        let Entry::Line(id) = entry else { continue };
        let Some(ExprKind::Bind { pattern, value, .. }) =
            module.expr(*id).map(|expr| &expr.kind)
        else {
            continue;
        };
        let Some(PatternKind::Name(bound)) =
            module.pattern(*pattern).map(|pattern| &pattern.kind)
        else {
            continue;
        };
        if bound.segments != [name] {
            continue;
        }
        let ExprKind::Arms(arms) = &module.expr(*value)?.kind else {
            return None;
        };
        let documentation = analysis.documentation_at(
            host,
            &crate::analysis::Source::This,
            bound.span.start,
        );
        let spots = arms
            .first()?
            .patterns
            .iter()
            .enumerate()
            .filter_map(|(slot, id)| match &module.pattern(*id)?.kind {
                PatternKind::Name(spot)
                | PatternKind::Default { name: spot, .. } => Some(Spot {
                    label: spot.segments.join("."),
                    ty: analysis.typed.pattern(*id)?.to_string(),
                    doc: documentation.as_ref().and_then(|doc| {
                        doc.parameter_at(slot)
                            .or_else(|| doc.parameter(&spot.segments.join(".")))
                    }),
                }),
                _ => None,
            })
            .collect();
        return Some(spots);
    }
    None
}

/// The command heading the stage that `before` ends inside, by its
/// name's segments.
pub(super) fn command(before: &str) -> Option<Vec<String>> {
    let tokens: Vec<Token> = lex(before)
        .tokens
        .into_iter()
        .map(|token| token.kind)
        .filter(|kind| !matches!(kind, Token::Newline | Token::Eof))
        .collect();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, kind) in tokens.iter().enumerate().rev() {
        match kind {
            Token::Symbol(
                Symbol::RParen | Symbol::RBrace | Symbol::RBracket,
            ) => {
                depth += 1;
            }
            Token::Symbol(
                Symbol::LParen | Symbol::LBrace | Symbol::LBracket,
            ) => {
                if depth == 0 {
                    start = index + 1;
                    break;
                }
                depth -= 1;
            }
            Token::Symbol(
                Symbol::Pipe
                | Symbol::PipeGood
                | Symbol::PipeBad
                | Symbol::Or
                | Symbol::And
                | Symbol::Assign
                | Symbol::FatArrow
                | Symbol::Comma,
            ) if depth == 0 => {
                start = index + 1;
                break;
            }
            _ => {}
        }
    }
    match tokens.get(start)? {
        Token::Name(segments) => Some(segments.clone()),
        _ => None,
    }
}

/// The labeled spots of `command`, each with whether it is a Bool.
pub(super) fn spots(
    analysis: &Analysis,
    host: &Host,
    command: &[String],
) -> Vec<(String, bool)> {
    match command {
        [name] => document_spots(&analysis.module, name)
            .or_else(|| {
                let commands = host.declarations.commands.as_ref()?;
                let text = host.source("commands")?.1;
                declared_spots(commands, text, name)
            })
            .or_else(|| {
                declared_spots(
                    &host.declarations.prelude,
                    decl::prelude_source(),
                    name,
                )
            })
            .unwrap_or_default(),
        [parents @ .., name] if !parents.is_empty() => host
            .declarations
            .get_module(&parents.join("."))
            .and_then(|namespace| {
                declared_spots(namespace, host.source(&namespace.name)?.1, name)
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The spots of a function the document binds at its top level: the
/// names of its first arm's head.
fn document_spots(module: &Module, name: &str) -> Option<Vec<(String, bool)>> {
    for entry in &module.entries {
        let Entry::Line(id) = entry else { continue };
        let Some(ExprKind::Bind { pattern, value, .. }) =
            module.expr(*id).map(|expr| &expr.kind)
        else {
            continue;
        };
        let Some(PatternKind::Name(bound)) =
            module.pattern(*pattern).map(|pattern| &pattern.kind)
        else {
            continue;
        };
        if bound.segments != [name] {
            continue;
        }
        let ExprKind::Arms(arms) = &module.expr(*value)?.kind else {
            return Some(Vec::new());
        };
        let head = arms.first()?;
        return Some(
            head.patterns
                .iter()
                .filter_map(|id| match &module.pattern(*id)?.kind {
                    PatternKind::Name(name)
                    | PatternKind::Default { name, .. } => {
                        Some((name.segments.join("."), false))
                    }
                    _ => None,
                })
                .collect(),
        );
    }
    None
}

/// The labeled spots of a declared function of `namespace`, whose
/// source is `text`.
fn declared_spots(
    namespace: &Namespace,
    text: &str,
    name: &str,
) -> Option<Vec<(String, bool)>> {
    let Declared::Function { spots, .. } = &namespace.value(name)?.kind else {
        return Some(Vec::new());
    };
    Some(
        spots
            .iter()
            .filter_map(|spot| {
                let label = spot.name.clone()?;
                let span = namespace.module.ty(spot.ty)?.span;
                let ty = text.get(span.start..span.end).unwrap_or_default();
                Some((label, ty.trim() == "Bool"))
            })
            .collect(),
    )
}
