//! Explicit documentation placement, checked independently of ordinary layouts.
use super::{layout, markdown, syntax, Options, SignatureStyle};
use crate::{
    ast::{
        self, Arm, ExprKind, ImplMember, ItemKind, Module, PatternKind, TypeId,
    },
    documentation::{self, LogicalBlock, ParameterStyle, Text},
    lex::{lex, Lexed},
    parse::parse,
    token::{Keyword, Kind, Span, Symbol, Token},
};
use alloc::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    string::{String, ToString},
    vec::Vec,
};

type Range = (usize, usize);
type Edit = (Span, String, Vec<(Span, usize)>);

struct Site<'a> {
    owner: Span,
    arms: &'a [Arm],
    annotation: Option<TypeId>,
    definition: Option<&'a Text>,
    canonical: bool,
    constructor: bool,
    declarations: bool,
}

/// Moving only proven complete groups leaves malformed or shared bodies intact.
pub(super) fn convert(
    text: &str,
    style: ParameterStyle,
    options: Options,
    declarations: bool,
) -> Result<String, &'static str> {
    let original = lex(text);
    if !original
        .tokens
        .iter()
        .any(|token| matches!(token.kind, Kind::Doc(_)))
    {
        return Ok(String::from(text));
    }
    let module = parsed(original.clone())?;
    let blocks = module.logical_documentation_blocks();
    let issues: BTreeSet<_> = module
        .documentation_issues()
        .into_iter()
        .map(|issue| (issue.span.start, issue.span.end))
        .collect();
    let mut by_owner: BTreeMap<Range, Vec<&LogicalBlock<'_>>> = BTreeMap::new();
    for block in &blocks {
        if let (Some(owner), Some(_)) = (block.owner, &block.parameter) {
            by_owner
                .entry((owner.start, owner.end))
                .or_default()
                .push(block);
        }
    }
    let mut edits = Vec::new();
    for site in sites(&module, declarations) {
        let Some(parameters) =
            by_owner.get(&(site.owner.start, site.owner.end))
        else {
            continue;
        };
        let invalid = parameters.iter().any(|block| {
            block.text.lines.first().is_none_or(|line| {
                issues.contains(&(line.source.start, line.source.end))
            })
        });
        if invalid {
            continue;
        }
        if let Some(owner_edits) =
            owner(text, &original, &module, &site, parameters, style, options)
        {
            edits.extend(owner_edits);
        }
    }
    if edits.is_empty() {
        return Ok(String::from(text));
    }
    let before = meaning(
        &module,
        &original,
        options.signature == SignatureStyle::Shared,
    );
    let output = apply(text, edits)?;
    let lexed = lex(&output);
    let reparsed = parsed(lexed.clone())?;
    if lexemes(text, &original) != lexemes(&output, &lexed)
        || super::comments(text, &original) != super::comments(&output, &lexed)
        || before
            != meaning(
                &reparsed,
                &lexed,
                options.signature == SignatureStyle::Shared,
            )
        || syntax::code_shape(module) != syntax::code_shape(reparsed)
    {
        return Err(
            "documentation placement would change what the file reads as",
        );
    }
    Ok(output)
}

fn parsed(lexed: Lexed) -> Result<Module, &'static str> {
    parse(lexed).map_err(|_| {
        "the selected documentation layout cannot preserve this syntax"
    })
}

fn sites(module: &Module, declarations: bool) -> Vec<Site<'_>> {
    let mut owners = BTreeMap::new();
    for expression in &module.expressions {
        if let ExprKind::Bind {
            value,
            annotation,
            doc,
            ..
        } = &expression.kind
        {
            owners
                .insert(value.0, (expression.span, *annotation, doc.as_ref()));
        }
    }
    let mut result = Vec::new();
    for entry in &module.entries {
        let ast::Entry::Item(item) = entry else {
            continue;
        };
        if let ItemKind::Impl { members, .. } = &item.kind {
            for member in members {
                match member {
                    ImplMember::Named {
                        span,
                        value: Some(value),
                        annotation,
                        doc,
                        ..
                    } => {
                        owners.insert(
                            value.0,
                            (*span, *annotation, doc.as_ref()),
                        );
                    }
                    ImplMember::Constructor { arm, doc } => result.push(Site {
                        owner: arm.span,
                        arms: core::slice::from_ref(arm),
                        annotation: None,
                        definition: doc.as_ref(),
                        canonical: true,
                        constructor: true,
                        declarations,
                    }),
                    ImplMember::Named { .. } => {}
                }
            }
        }
    }
    for (index, expression) in module.expressions.iter().enumerate() {
        if let ExprKind::Arms(arms) = &expression.kind {
            let found = owners.get(&index);
            result.push(Site {
                owner: found.map_or(expression.span, |owner| owner.0),
                arms,
                annotation: found.and_then(|owner| owner.1),
                definition: found.and_then(|owner| owner.2),
                canonical: found.is_some(),
                constructor: false,
                declarations,
            });
        }
    }
    result
}

fn owner(
    text: &str,
    lexed: &Lexed,
    module: &Module,
    site: &Site<'_>,
    parameters: &[&LogicalBlock<'_>],
    style: ParameterStyle,
    options: Options,
) -> Option<Vec<Edit>> {
    if (style == ParameterStyle::Entries
        && (!site.canonical || site.arms.len() != 1))
        || (site.constructor
            && matches!(
                style,
                ParameterStyle::Staircase | ParameterStyle::StaircaseNamed
            ))
    {
        return None;
    }
    // A shared canonical body is not several independent arm bodies/examples.
    if parameters.iter().any(|block| {
        let parameter = block.parameter.as_ref().unwrap();
        parameter.arm.is_none()
            || parameter.slot.is_none()
            || parameter.pattern.is_none()
    }) {
        return None;
    }
    if options.signature == SignatureStyle::Shared
        && !shareable_owner(text, module, site, parameters, options.width)
    {
        return None;
    }
    let mut ordered = parameters.to_vec();
    ordered.sort_by_key(|block| {
        let parameter = block.parameter.as_ref().unwrap();
        (parameter.arm.map(|arm| arm.start), parameter.slot)
    });
    if matches!(
        style,
        ParameterStyle::Entries | ParameterStyle::StaircaseNamed
    ) && ordered
        .iter()
        .any(|block| spelling(module, block, style).is_none())
    {
        return None;
    }
    let public_labels = site.declarations
        || site.annotation.is_some_and(|annotation| {
            documentation::labels(module, annotation)
                .iter()
                .any(Option::is_some)
        });
    if style == ParameterStyle::Entries
        && public_labels
        && ordered
            .iter()
            .any(|block| block.parameter.as_ref().unwrap().label.is_none())
    {
        return None;
    }
    if site.declarations
        && ordered.iter().any(|block| {
            let parameter = block.parameter.as_ref().unwrap();
            parameter.style == ParameterStyle::Entries
                && (parameter.label.is_none()
                    || parameter.label != parameter.name)
        })
    {
        return None;
    }
    let mut edits = Vec::new();
    for arm in site.arms {
        let blocks: Vec<_> = ordered
            .iter()
            .copied()
            .filter(|block| {
                block.parameter.as_ref().unwrap().arm == Some(arm.span)
            })
            .collect();
        if blocks.is_empty()
            || (style == ParameterStyle::Entries
                && arm.documentation.is_empty())
        {
            continue;
        }
        edits.push(header(text, lexed, module, site, arm, &blocks, options)?);
    }
    definition(text, lexed, module, site, &ordered, options, &mut edits)?;
    Some(edits)
}

fn shareable_owner(
    text: &str,
    module: &Module,
    site: &Site<'_>,
    parameters: &[&LogicalBlock<'_>],
    width: usize,
) -> bool {
    if site.arms.len() != 1 || !site.canonical {
        return false;
    }
    if parameters.iter().any(|block| {
        documentation::parse_body(&block.text)
            .examples
            .iter()
            .any(|example| {
                !example.closed
                    || block.text[example.span.start..example.span.end]
                        .starts_with(char::is_whitespace)
            })
    }) {
        return false;
    }
    site.annotation
        .and_then(|annotation| module.ty(annotation))
        .is_none_or(|annotation| {
            site.arms.iter().all(|arm| {
                layout::shared_columns(text, module, annotation, arm, width)
                    .is_some()
            })
        })
}

fn spelling<'a>(
    module: &'a Module,
    block: &'a LogicalBlock<'_>,
    style: ParameterStyle,
) -> Option<&'a str> {
    let parameter = block.parameter.as_ref()?;
    if style == ParameterStyle::Entries {
        if let Some(label) = parameter.label.as_deref() {
            return Some(label);
        }
    }
    let mut pattern = parameter.pattern?;
    loop {
        match &module.pattern(pattern)?.kind {
            PatternKind::Name(name) | PatternKind::Default { name, .. }
                if name.segments.len() == 1 && !name.is_uppercase() =>
            {
                return Some(&name.segments[0]);
            }
            PatternKind::Group(inner) => pattern = *inner,
            _ => return None,
        }
    }
}

fn definition(
    text: &str,
    lexed: &Lexed,
    module: &Module,
    site: &Site<'_>,
    parameters: &[&LogicalBlock<'_>],
    options: Options,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    let style = options.docs?;
    let mut parent = if options.signature == SignatureStyle::Shared
        && style != ParameterStyle::Entries
    {
        promoted_parent(module, site)
    } else {
        site.definition.and_then(|definition| {
            let parts: Vec<_> = documentation::definition_parts(definition)
                .into_iter()
                .filter_map(|(parameter, text)| {
                    parameter.is_none().then_some(text.text.clone())
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        })
    };
    if style == ParameterStyle::Entries {
        let entries = parameters
            .iter()
            .map(|block| {
                let name = spelling(module, block, style)?;
                let mut lines = block.text.split('\n');
                let mut entry =
                    alloc::format!("- {name}: {}", lines.next().unwrap());
                for line in lines {
                    entry.push_str("\n  \\ ");
                    entry.push_str(line);
                }
                Some(entry)
            })
            .collect::<Option<Vec<_>>>()?
            .join("\n");
        if let Some(parent) = &mut parent {
            parent.push('\n');
            parent.push_str(&entries);
        } else {
            parent = Some(entries);
        }
    }
    if let Some(raw) = site.definition {
        let span = definition_span(text, lexed, raw, parent.is_none())?;
        let indent = layout::column(text, span.start);
        let replacement =
            parent.map_or_else(String::new, |body| rows(&body, indent));
        edits.push((span, replacement, Vec::new()));
    } else if let Some(parent) = parent {
        let start = if site.constructor {
            edits
                .iter()
                .map(|edit| edit.0.start)
                .min()
                .unwrap_or(site.owner.start)
        } else {
            declaration_start(lexed, site.owner.start)
        };
        let line = line_start(text, start);
        let prefix = &text[line..start];
        let own_row = prefix.trim_matches('\u{feff}').trim().is_empty();
        let indent = if own_row {
            layout::column(text, start)
        } else {
            4
        };
        let mut replacement = String::new();
        if !own_row {
            replacement.push('\n');
            replacement.push_str(&" ".repeat(indent));
        }
        let first_code = !lexed
            .tokens
            .iter()
            .any(|token| code(token) && token.span.start < start);
        if first_code && module.doc.is_none() {
            replacement.push_str("##\n\n");
            replacement.push_str(&" ".repeat(indent));
        }
        replacement.push_str(&rows(&parent, indent));
        replacement.push('\n');
        replacement.push_str(&" ".repeat(indent));
        edits.push((Span { start, end: start }, replacement, Vec::new()));
    }
    Some(())
}

fn promoted_parent(module: &Module, site: &Site<'_>) -> Option<String> {
    let parts: Vec<_> = module
        .logical_documentation_blocks()
        .into_iter()
        .filter(|block| block.owner == Some(site.owner))
        .filter_map(|block| {
            let text = if block.parameter.is_none() {
                block.text.to_string()
            } else {
                documentation::parse_body(&block.text)
                    .examples
                    .iter()
                    .map(|example| {
                        block.text[example.span.start..example.span.end]
                            .trim_end_matches('\n')
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            (!text.is_empty()).then_some(text)
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn definition_span(
    text: &str,
    lexed: &Lexed,
    raw: &Text,
    removing: bool,
) -> Option<Span> {
    let first = doc_token(lexed, raw.lines.first()?.source)?;
    let last = doc_token(lexed, raw.lines.last()?.source)?;
    let mut span = Span {
        start: first.span.start,
        end: last.span.end,
    };
    if removing {
        let start = line_start(text, span.start);
        if text[start..span.start].trim().is_empty() {
            span.start = start;
        }
        // Delete the removed row's terminator, not an outside blank boundary.
        if text.as_bytes().get(span.end) == Some(&b'\n') {
            span.end += 1;
        }
    }
    Some(span)
}

fn doc_token(lexed: &Lexed, source: Span) -> Option<&Token> {
    let index = lexed
        .tokens
        .partition_point(|token| token.span.start <= source.start);
    lexed.tokens[..index].iter().rev().find(|token| {
        matches!(token.kind, Kind::Doc(_)) && source.end <= token.span.end
    })
}

fn rows(body: &str, indent: usize) -> String {
    body.split('\n')
        .map(|line| {
            if line.is_empty() {
                String::from("##")
            } else {
                alloc::format!("## {line}")
            }
        })
        .collect::<Vec<_>>()
        .join(&alloc::format!("\n{}", " ".repeat(indent)))
}

fn declaration_start(lexed: &Lexed, start: usize) -> usize {
    let before = lexed
        .tokens
        .partition_point(|token| token.span.end <= start);
    lexed.tokens[..before]
        .iter()
        .rev()
        .find(|token| code(token) && token.span.end <= start)
        .filter(|token| token.kind == Kind::Kw(Keyword::Pub))
        .map_or(start, |token| token.span.start)
}

fn header(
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

fn apply(text: &str, mut edits: Vec<Edit>) -> Result<String, &'static str> {
    // Longer edits lead their descendants; only preserved source can contain them.
    edits.sort_by_key(|(span, _, _)| {
        (
            span.start,
            span.start != span.end,
            core::cmp::Reverse(span.end),
        )
    });
    apply_range(
        text,
        Span {
            start: 0,
            end: text.len(),
        },
        &edits,
    )
}

fn apply_range(
    text: &str,
    range: Span,
    edits: &[Edit],
) -> Result<String, &'static str> {
    let mut output = String::new();
    let mut end = range.start;
    let mut index = 0;
    while let Some((span, replacement, sources)) = edits.get(index) {
        if span.start < end || span.start > span.end || span.end > range.end {
            return Err("documentation placement edits overlap");
        }
        output.push_str(&text[end..span.start]);
        let next = index
            + 1
            + edits[index + 1..]
                .partition_point(|edit| edit.0.start < span.end);
        let children = &edits[index + 1..next];
        let mut copied = 0;
        let mut consumed = 0;
        for (source, offset) in sources {
            output.push_str(&replacement[copied..*offset]);
            let first =
                children.partition_point(|edit| edit.0.start < source.start);
            let last =
                children.partition_point(|edit| edit.0.start < source.end);
            output.push_str(&apply_range(
                text,
                *source,
                &children[first..last],
            )?);
            consumed += last - first;
            copied = offset + source.end - source.start;
        }
        if consumed != children.len() {
            return Err("documentation placement edits overlap");
        }
        output.push_str(&replacement[copied..]);
        end = span.end;
        index = next;
    }
    output.push_str(&text[end..range.end]);
    Ok(output)
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |newline| newline + 1)
}

const fn code(token: &Token) -> bool {
    !matches!(token.kind, Kind::Doc(_) | Kind::Newline | Kind::Eof)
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

pub(super) fn lexemes<'a>(
    text: &'a str,
    lexed: &'a Lexed,
) -> Vec<(&'a Kind, &'a str)> {
    lexed
        .tokens
        .iter()
        .filter(|token| code(token))
        .map(|token| (&token.kind, &text[token.span.start..token.span.end]))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
struct Meaning {
    prose: BTreeMap<Option<Range>, String>,
    parameters: Vec<ParameterMeaning>,
    issues: Vec<String>,
    examples: BTreeMap<Option<Range>, Vec<(String, String, bool)>>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ParameterMeaning {
    owner: Range,
    arm: Option<Range>,
    slot: Option<usize>,
    pattern: Option<usize>,
    unknown_name: Option<String>,
    markdown: String,
}

fn meaning(module: &Module, lexed: &Lexed, shared: bool) -> Meaning {
    let tokens: Vec<_> =
        lexed.tokens.iter().filter(|token| code(token)).collect();
    let coordinates = |span: Span| {
        (
            tokens.partition_point(|token| token.span.end <= span.start),
            tokens.partition_point(|token| token.span.start < span.end),
        )
    };
    let mut result = Meaning {
        prose: BTreeMap::new(),
        parameters: Vec::new(),
        examples: BTreeMap::new(),
        issues: module
            .documentation_issues()
            .into_iter()
            .map(|issue| issue.reason.to_string())
            .collect(),
    };
    for block in module.logical_documentation_blocks() {
        let owner = block.owner.map(coordinates);
        let markdown = if shared {
            for example in documentation::parse_body(&block.text).examples {
                result.examples.entry(owner).or_default().push((
                    example.info.to_string(),
                    example.code.to_string(),
                    example.closed,
                ));
            }
            markdown::canonical(&markdown::without_examples(&block.text))
        } else {
            block.text.to_string()
        };
        if let Some(parameter) = block.parameter {
            result.parameters.push(ParameterMeaning {
                owner: owner.unwrap(),
                arm: parameter.arm.map(coordinates),
                slot: parameter.slot,
                pattern: parameter.pattern.map(|pattern| pattern.0),
                unknown_name: parameter
                    .name
                    .filter(|_| parameter.slot.is_none()),
                markdown,
            });
        } else if owner.is_some() || !block.text.is_empty() {
            match result.prose.entry(owner) {
                Entry::Vacant(entry) => {
                    entry.insert(markdown);
                }
                Entry::Occupied(mut entry) => {
                    entry.get_mut().push('\n');
                    entry.get_mut().push_str(&markdown);
                }
            }
        }
    }
    if shared {
        result.prose.retain(|_, prose| {
            *prose = markdown::canonical(prose);
            !prose.is_empty()
        });
    }
    result.parameters.sort();
    result.issues.sort();
    result
}

pub(super) fn shared_requirements(
    module: &Module,
    arm: &Arm,
) -> Vec<(usize, usize)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicting_edits_are_still_refused() {
        for spans in [
            [Span { start: 0, end: 3 }, Span { start: 2, end: 4 }],
            [Span { start: 0, end: 4 }, Span { start: 1, end: 2 }],
        ] {
            let edits = spans
                .into_iter()
                .map(|span| (span, String::new(), Vec::new()))
                .collect();
            assert_eq!(
                apply("abcd", edits),
                Err("documentation placement edits overlap")
            );
        }
    }
}
