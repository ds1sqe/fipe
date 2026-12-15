//! Markdown pages, documentation links and parameter anchors.
use super::{cards::binder_site, unique, Destination, Registry, Source};
use fipe_ast::documentation::{self, LogicalBlock, Text};
use fipe_base::token::Span;
use fipe_semantic::resolve::{Origin, Target};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

pub(super) fn render(
    source: &Source,
    sources: &[Source],
    registry: &Registry,
    emitted: &mut Vec<Destination>,
) -> String {
    let mut output = format!(
        "<a id=\"module\"></a>\n# {}\n\n",
        markdown_text(&source.label)
    );
    for other in sources {
        let destination = registry
            .target(&Target::Module(other.home.clone()), &source.home)
            .expect("registered module");
        output.push_str(&registry.link(
            &markdown_text(&other.label),
            destination,
            emitted,
        ));
        output.push_str("  \n");
    }
    output.push('\n');
    let blocks = source.module.logical_documentation_blocks();
    append_blocks(
        source,
        &blocks,
        None,
        "module",
        registry,
        emitted,
        &mut output,
    );
    let mut owners = BTreeSet::new();
    for card in &source.cards {
        write!(
            output,
            "<a id=\"{}\"></a>\n## {} `{}`\n\n",
            card.anchor, card.kind, card.name
        )
        .expect("string write");
        output.push_str(&fence(&card.signature));
        if let Some(target) = &card.alias {
            output.push_str("Re-export of ");
            if let Some(destination) = registry.target(target, &source.home) {
                output.push_str(&registry.link(
                    "original definition",
                    destination,
                    emitted,
                ));
            } else {
                output.push_str("an unavailable original definition");
            }
            output.push_str(".\n\n");
        }
        if let Some(owner) = card.owner.filter(|owner| owners.insert(*owner)) {
            append_blocks(
                source,
                &blocks,
                Some(owner),
                &card.anchor,
                registry,
                emitted,
                &mut output,
            );
        }
    }
    output
}

fn append_blocks(
    source: &Source,
    blocks: &[LogicalBlock<'_>],
    owner: Option<Span>,
    anchor: &str,
    registry: &Registry,
    emitted: &mut Vec<Destination>,
    output: &mut String,
) {
    let parameter_ids = parameter_ids(blocks, owner, anchor);
    for (index, block) in blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.owner == owner)
    {
        if let Some(parameter) = &block.parameter {
            let id = &parameter_ids[&index];
            let label = parameter
                .label
                .as_ref()
                .or(parameter.name.as_ref())
                .cloned()
                .unwrap_or_else(|| {
                    parameter.slot.map_or_else(
                        || "unresolved".into(),
                        |slot| format!("slot {slot}"),
                    )
                });
            write!(output, "<a id=\"{id}\"></a>\n### Parameter `{label}`\n\n")
                .expect("string write");
        }
        output.push_str(&prose(source, &block.text, registry, emitted));
        output.push_str("\n\n");
    }
    for issue in source.module.documentation_issues() {
        if blocks.iter().any(|block| {
            block.owner == owner
                && block.text.text_offset(issue.span.start).is_some()
        }) {
            write!(
                output,
                "Documentation attachment: {}: {}.\n\n",
                issue.reason.entry().label(),
                issue.reason
            )
            .expect("string write");
        }
    }
}

fn parameter_ids(
    blocks: &[LogicalBlock<'_>],
    owner: Option<Span>,
    anchor: &str,
) -> BTreeMap<usize, String> {
    let arms: BTreeSet<_> = blocks
        .iter()
        .filter(|block| block.owner == owner)
        .filter_map(|block| block.parameter.as_ref()?.arm)
        .collect();
    let mut unknown = 0;
    let mut counts = BTreeMap::new();
    let mut result = BTreeMap::new();
    for (index, block) in blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.owner == owner)
    {
        let Some(parameter) = &block.parameter else {
            continue;
        };
        let identity = parameter.slot.map_or_else(
            || {
                unknown += 1;
                format!("unresolved-{unknown}")
            },
            |slot| format!("slot-{slot}"),
        );
        let arm = if arms.len() > 1 {
            format!(
                "-arm-{}",
                arms.iter()
                    .position(|arm| Some(*arm) == parameter.arm)
                    .map_or(0, |arm| arm + 1)
            )
        } else {
            String::new()
        };
        let stem = format!("{anchor}-parameter-{identity}{arm}");
        let count = counts.entry(stem.clone()).or_insert(0);
        let id = if *count == 0 {
            stem
        } else {
            format!("{stem}-{}", *count)
        };
        *count += 1;
        result.insert(index, id);
    }
    result
}

pub(super) fn register_parameters(
    source: &Source,
    registry: &mut Registry,
) -> Result<(), String> {
    let blocks = source.module.logical_documentation_blocks();
    let mut owners = BTreeSet::new();
    for card in &source.cards {
        let Some(owner) = card.owner.filter(|owner| owners.insert(*owner))
        else {
            continue;
        };
        for (index, anchor) in parameter_ids(&blocks, Some(owner), &card.anchor)
        {
            let destination = Destination {
                page: source.page.clone(),
                anchor,
            };
            registry.insert_anchor(&destination)?;
            if let Some(site) = blocks[index]
                .parameter
                .as_ref()
                .and_then(|parameter| parameter.pattern)
                .and_then(|pattern| binder_site(&source.module, pattern))
            {
                unique(
                    &mut registry.sites,
                    (source.home.clone(), site),
                    destination,
                );
            }
        }
    }
    Ok(())
}

fn prose(
    source: &Source,
    text: &Text,
    registry: &Registry,
    emitted: &mut Vec<Destination>,
) -> String {
    let mut output = String::new();
    let mut at = 0;
    for link in documentation::parse_body(text).links {
        let destination = text.source_span(link.span).and_then(|span| {
            let resolved = source
                .resolved
                .documentation_links
                .iter()
                .find(|link| link.span == span)?;
            if !resolved.errors.is_empty() {
                return None;
            }
            let target = resolved.target.as_ref()?;
            if matches!(target, Target::Members { .. }) {
                let typed = source
                    .typed
                    .iter()
                    .find(|link| link.span == span && link.issues.is_empty())?;
                let (origin, site) =
                    typed.members.last()?.destination.as_ref()?;
                let origin = if *origin == Origin::This {
                    source.home.clone()
                } else {
                    origin.clone()
                };
                registry.sites.get(&(origin, *site))?.as_ref()
            } else {
                registry.target(target, &source.home)
            }
        });
        if let Some(destination) = destination {
            output.push_str(&text[at..link.span.start]);
            output.push_str(&registry.link(
                &format!("`{}`", link.target),
                destination,
                emitted,
            ));
            at = link.span.end;
        }
    }
    output.push_str(&text[at..]);
    output
}

fn markdown_text(text: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            if character.is_ascii_punctuation() {
                escaped.push('\\');
            }
            escaped.push(character);
        }
    }
    escaped
}

pub(super) fn fence(text: &str) -> String {
    let longest = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let ticks = "`".repeat(3.max(longest + 1));
    format!("{ticks}fipe\n{text}\n{ticks}\n\n")
}
