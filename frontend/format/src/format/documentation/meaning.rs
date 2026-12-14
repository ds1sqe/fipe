//! Documentation meaning compared before and after placement.
use super::{code, Range};
use crate::{
    ast::Module, documentation, format::markdown, lex::Lexed, token::Span,
};
use alloc::{
    collections::{btree_map::Entry, BTreeMap},
    string::{String, ToString},
    vec::Vec,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Meaning {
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

pub(super) fn meaning(module: &Module, lexed: &Lexed, shared: bool) -> Meaning {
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
