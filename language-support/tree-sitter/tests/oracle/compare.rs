//! Compare grammar nodes and errors with the parser across a set of inputs.

use super::*;

use super::crate_nodes::expected;
use std::fmt::Write as _;

// The grammar's side: named nodes mapped to the crate's kinds.

/// The oracle kind of a grammar node; `None` for a node not compared.
fn kind(node: &str) -> Option<&'static str> {
    Some(match node {
        "name" => "name",
        "upper_name" => "upper_name",
        "word" => "word",
        "path" => "path",
        "selector" => "selector",
        "integer" => "integer",
        "float" => "float",
        "string" => "string",
        "raw_string" => "raw_string",
        "unit" => "unit",
        "group" => "group",
        "tuple" => "tuple",
        "list" => "list",
        "outcome" => "outcome",
        "instance" => "instance",
        "record" => "record",
        "field_value" => "field_value",
        "call" | "application" => "call",
        "flag_argument" => "flag",
        "field" => "field",
        "not" => "not",
        "binary" => "binary",
        "pipe" => "pipe",
        "binding" => "binding",
        "with" => "with",
        "if" => "if",
        "block" => "block",
        "arms" => "arms",
        "arm" => "arm",
        "constructor_pattern" => "constructor_pattern",
        "default_pattern" => "default_pattern",
        "group_pattern" => "group_pattern",
        "tuple_pattern" => "tuple_pattern",
        "list_pattern" => "list_pattern",
        "outcome_pattern" => "outcome_pattern",
        "record_pattern" => "record_pattern",
        "pattern_field" => "pattern_field",
        "rest_pattern" => "rest_pattern",
        "unit_type" => "unit_type",
        "named_type" => "named_type",
        "array_type" => "array_type",
        "number_sum" => "number_sum",
        "tuple_type" => "tuple_type",
        "both_type" => "both_type",
        "either_type" => "either_type",
        "not_type" => "not_type",
        "function_type" => "function_type",
        "qualified_type" => "qualified_type",
        "constraint" => "constraint",
        "labeled_type" => "labeled_type",
        "import" => "import",
        "type_item" => "type_item",
        "type_parameter" => "type_parameter",
        "field_declaration" => "field_declaration",
        "constructor" => "constructor",
        "member_limit" => "member_limit",
        "impl_item" => "impl_item",
        "impl_member" => "impl_member",
        "declaration" => "declaration",
        _ => return None,
    })
}

pub fn tree(text: &str) -> tree_sitter::Tree {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_fipe::LANGUAGE.into())
        .expect("the Fipe grammar loads");
    parser.parse(text, None).expect("a tree")
}

/// Every node of the tree, depth first.
pub fn walk(
    tree: &tree_sitter::Tree,
    mut visit: impl FnMut(tree_sitter::Node),
) {
    let mut cursor = tree.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// The grammar's nodes, or the first error or missing node.
fn found(text: &str) -> Result<Vec<Node>, String> {
    let tree = tree(text);
    let mut nodes = Vec::new();
    let mut error = None;
    walk(&tree, |node| {
        if (node.is_error() || node.is_missing()) && error.is_none() {
            error = Some(format!(
                "{} at {}..{}",
                if node.is_missing() {
                    "missing"
                } else {
                    "error"
                },
                node.start_byte(),
                node.end_byte()
            ));
        }
        if !node.is_named() {
            return;
        }
        if matches!(node.kind(), "import_prefix" | "import_alias") {
            let end =
                node.end_byte() - usize::from(node.kind() == "import_prefix");
            let word = &text[node.start_byte()..end];
            let last = word.rsplit('.').next().unwrap();
            let kind = if last.starts_with(char::is_uppercase) {
                "upper_name"
            } else {
                "name"
            };
            nodes.push((kind, node.start_byte(), end));
            return;
        }
        let Some(kind) = kind(node.kind()) else {
            return;
        };
        let span = match kind {
            "binary" | "pipe" => {
                node.child_by_field_name("operator").map_or_else(
                    || (node.start_byte(), node.end_byte()),
                    |operator| (operator.start_byte(), operator.end_byte()),
                )
            }
            _ => (node.start_byte(), node.end_byte()),
        };
        nodes.push((kind, span.0, span.1));
    });
    if let Some(error) = error {
        return Err(error);
    }
    nodes.sort_unstable();
    Ok(nodes)
}

/// Whether the tree has an error or missing node in the crate's
/// diagnostic's window: from the start of the line holding the last
/// token before the diagnostic (blank and comment-only lines hold none),
/// so that a recovery which flags the operator before a blank line still
/// counts, through its end.
fn error_at(text: &str, span: (usize, usize)) -> bool {
    let mut line = text[..span.0].rfind('\n').map_or(0, |at| at + 1);
    while line > 0 {
        let content = text[line..span.0.max(line)].trim();
        if !(content.is_empty() || content.starts_with('#')) {
            break;
        }
        line = text[..line - 1].rfind('\n').map_or(0, |at| at + 1);
    }
    let window = (line.min(span.0), span.1.max(span.0 + 1));
    let tree = tree(text);
    let mut hit = false;
    walk(&tree, |node| {
        if node.is_error() || node.is_missing() {
            let (start, end) = (node.start_byte(), node.end_byte());
            if start <= window.1 && window.0 <= end {
                hit = true;
            }
        }
    });
    hit
}

/// The differences between two sorted node lists, for a failure message.
fn difference(expected: &[Node], found: &[Node], text: &str) -> String {
    let show = |node: &Node| {
        let snippet = text.get(node.1..node.2).unwrap_or("?");
        let snippet: String = snippet.chars().take(40).collect();
        format!("{} {}..{} {:?}", node.0, node.1, node.2, snippet)
    };
    let mut out = String::new();
    for node in expected {
        if !found.contains(node) {
            let _ = writeln!(out, "  crate only: {}", show(node));
        }
    }
    for node in found {
        if !expected.contains(node) {
            let _ = writeln!(out, "  grammar only: {}", show(node));
        }
    }
    out
}

/// The outcome of comparing one source.
pub enum Verdict {
    Equal(usize),
    Rejected,
}

pub fn compare(label: &str, text: &str) -> Result<Verdict, String> {
    match expected(text) {
        Ok(expected) => {
            let found = found(text)
                .map_err(|error| format!("{label}: {error}\n{text}"))?;
            if expected == found {
                Ok(Verdict::Equal(expected.len()))
            } else {
                Err(format!(
                    "{label}: trees differ\n{}{text}",
                    difference(&expected, &found, text)
                ))
            }
        }
        Err(span) => {
            if error_at(text, span) {
                Ok(Verdict::Rejected)
            } else {
                Err(format!(
                    "{label}: the crate rejects it at {}..{}, the grammar \
                     has no error there\n{text}",
                    span.0, span.1
                ))
            }
        }
    }
}

/// Run every source; panic with every failure at once.
pub fn run(sources: &[(String, String)]) -> (usize, usize, usize) {
    let (mut equal, mut rejected, mut nodes) = (0, 0, 0);
    let mut failures = Vec::new();
    for (label, text) in sources {
        match compare(label, text) {
            Ok(Verdict::Equal(count)) => {
                equal += 1;
                nodes += count;
            }
            Ok(Verdict::Rejected) => rejected += 1,
            Err(failure) => failures.push(failure),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} sources fail:\n\n{}",
        failures.len(),
        sources.len(),
        failures.join("\n")
    );
    (equal, rejected, nodes)
}
