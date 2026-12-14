//! Documentation placement by owner: its edits applied and checked, plus the code lexemes and shared column needs other layouts use.
use super::{layout, markdown, syntax, Options, SignatureStyle};
use crate::{
    ast::{
        self, Arm, ExprKind, ImplMember, ItemKind, Module, PatternKind, TypeId,
    },
    documentation::{self, LogicalBlock, ParameterStyle, Text},
    lex::{lex, Lexed},
    parse::parse,
    token::{Kind, Span, Token},
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};
use columns::header;
use definition::definition;
use meaning::meaning;

mod columns;
mod definition;
mod meaning;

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
#[path = "documentation_tests.rs"]
mod tests;
