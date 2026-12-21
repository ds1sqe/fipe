//! Code actions.
//!
//! A `use` for an unknown name a host module or a file beside the
//! document exports, the inferred scheme written as an unannotated
//! binding's annotation, and `fipe-semantic`'s suggestions as quick fixes
//! (double parentheses to keep a tuple, or `||` or `|:` into a text place).
use std::path::Path;

use fipe_ast::ast::{self, Entry, ExprKind, ItemKind, PatternKind};
use fipe_base::{error, token};
use fipe_lex::lex::lex;
use fipe_parse::parse::parse_partial;

use crate::analysis::Analysis;
use crate::loader::Host;

/// One action: its title, the kind the protocol names, and the text
/// edits as byte spans replaced by text.
pub struct Action {
    pub title: String,
    pub kind: &'static str,
    pub edits: Vec<((usize, usize), String)>,
}

/// The actions for `start..end` of the document at `path`.
///
/// `diagnostics` are the ones the client sent (their spans and the
/// catalogue entries they name); `check` analyses a candidate text and
/// counts its diagnostics, for the actions offered only when the result
/// checks.
///
/// ```
/// use fipe_lsp::{actions::code::actions, analysis::Analysis, loader::Host};
/// let mut host = Host::default();
/// let source = "pub trim: String -> String";
/// host.sources.push(("text".into(), "text.fipe".into(), source.into()));
/// host.declarations.module("text", source).unwrap();
/// let text = "trim \"a\"";
/// let analyse = |text: &str| Analysis::new(text, None, &host, &|_| None);
/// let analysis = analyse(text);
/// let found = actions(
///     &analysis,
///     &host,
///     None,
///     (0, 4),
///     &analysis.entries(),
///     &|source| analyse(source).diagnostics.len(),
/// );
/// assert_eq!(found.len(), 1);
/// assert_eq!(found[0].title, "Import `text.trim`");
/// // A diagnostic sent back without its entry gives no action.
/// let none = actions(&analysis, &host, None, (0, 4), &[((0, 4), None)], &|_| 0);
/// assert!(none.is_empty());
/// ```
#[must_use]
pub fn actions(
    analysis: &Analysis,
    host: &Host,
    path: Option<&Path>,
    (start, end): (usize, usize),
    diagnostics: &[((usize, usize), Option<&error::Entry>)],
    check: &dyn Fn(&str) -> usize,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let overlaps = |(from, to): (usize, usize)| from <= end && start <= to;
    for (span, entry) in diagnostics {
        if !overlaps(*span) {
            continue;
        }
        let Some(entry) = *entry else { continue };
        if *entry == error::res::UNKNOWN_NAME
            || *entry == error::res::UNKNOWN_NAME_IN
        {
            let name = analysis.text.get(span.0..span.1).unwrap_or_default();
            for module in exporters(analysis, host, path, name) {
                let action = use_action(analysis, &module, name);
                let mut candidate = analysis.text.clone();
                for ((start, end), replacement) in action.edits.iter().rev() {
                    candidate.replace_range(*start..*end, replacement);
                }
                if check(&candidate) < analysis.diagnostics.len() {
                    actions.push(action);
                }
            }
        }
        if *entry == error::typ::OUTCOME_TEXT {
            if let Some(at) = pipe_before(&analysis.text, *span) {
                for (operator, what) in
                    [("||", "the good side"), ("|:", "the payload")]
                {
                    actions.push(Action {
                        title: format!("Pipe {what} with `{operator}`"),
                        kind: "quickfix",
                        edits: vec![((at, at + 1), String::from(operator))],
                    });
                }
            }
        }
    }
    for warning in &analysis.typed.warnings {
        let span = (warning.span.start, warning.span.end);
        if !overlaps(span) {
            continue;
        }
        if let Some((open, close)) = last_group(&analysis.text, span) {
            actions.push(Action {
                title: String::from("Keep the tuple: double the parentheses"),
                kind: "quickfix",
                edits: vec![
                    ((open, open + 1), String::from("((")),
                    ((close, close + 1), String::from("))")),
                ],
            });
        }
    }
    // The annotation is the language's form of a signature (`name: T =
    // value`), so it is offered only when the document checks with it
    // written.
    for (name, (name_start, name_end), scheme) in unannotated(analysis) {
        if !overlaps((name_start, name_end)) {
            continue;
        }
        let annotation = format!(": {scheme}");
        let mut candidate = analysis.text.clone();
        candidate.insert_str(name_end, &annotation);
        if check(&candidate) == 0 {
            actions.push(Action {
                title: format!("Annotate `{name}{annotation}`"),
                kind: "refactor.rewrite",
                edits: vec![((name_end, name_end), annotation)],
            });
        }
    }
    actions
}

/// The host modules and files beside the document that export `name`.
fn exporters(
    analysis: &Analysis,
    host: &Host,
    path: Option<&Path>,
    name: &str,
) -> Vec<String> {
    let mut found = Vec::new();
    for (module, _, _) in &host.sources {
        if module == "commands" {
            continue;
        }
        let Some(namespace) = host.declarations.get_module(module) else {
            continue;
        };
        if namespace.value(name).is_some() || namespace.ty(name).is_some() {
            found.push(module.clone());
        }
    }
    let Some(dir) = path.and_then(Path::parent) else {
        return found;
    };
    let mut candidates = Vec::new();
    if let Some(path) = path {
        for (directory, prefix) in
            [(path.with_extension(""), "self."), (dir.to_path_buf(), "")]
        {
            let mut paths: Vec<_> = std::fs::read_dir(directory)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension().is_some_and(|ext| ext == "fipe")
                })
                .collect();
            paths.sort();
            candidates.extend(paths.into_iter().map(|path| (path, prefix)));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for (sibling, prefix) in candidates {
        let Some(stem) = sibling.file_stem().and_then(|stem| stem.to_str())
        else {
            continue;
        };
        let module_name = format!("{prefix}{stem}");
        if path.is_some_and(|path| path == sibling)
            || !seen.insert(module_name.clone())
            || (prefix.is_empty()
                && host.declarations.get_module(&module_name).is_some())
        {
            continue;
        }
        let module = analysis
            .files
            .iter()
            .find(|file| file.path == sibling)
            .map(|file| file.module.clone())
            .or_else(|| {
                std::fs::read_to_string(&sibling)
                    .ok()
                    .map(|text| parse_partial(lex(&text)))
            });
        let Some(module) = module else { continue };
        if exports(&module).into_iter().any(|export| export == name) {
            found.push(module_name);
        }
    }
    found
}

/// `use module.name` inserted after the document's last `use` line, or
/// after its header and module documentation.
fn use_action(analysis: &Analysis, module: &str, name: &str) -> Action {
    let text = &analysis.text;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let at = analysis
        .module
        .entries
        .iter()
        .filter_map(|entry| {
            if let Entry::Item(item) = entry {
                matches!(item.kind, ItemKind::Use { .. })
                    .then_some(item.span.end)
            } else {
                None
            }
        })
        .max()
        .map_or_else(
            || {
                let doc_end = analysis
                    .module
                    .doc
                    .as_ref()
                    .and_then(|doc| doc.lines.last())
                    .map_or(0, |line| line.source.end);
                let lexed = lex(text);
                let first = lexed
                    .tokens
                    .iter()
                    .find(|token| {
                        token.span.start >= doc_end
                            && !matches!(token.kind, token::Kind::Newline)
                    })
                    .map_or(text.len(), |token| token.span.start);
                text[..first].rfind('\n').map_or_else(
                    || {
                        if text.starts_with('\u{feff}') {
                            '\u{feff}'.len_utf8()
                        } else {
                            0
                        }
                    },
                    |at| at + 1,
                )
            },
            |end| text[end..].find('\n').map_or(text.len(), |i| end + i + 1),
        );
    let line = format!("use {module}.{name}{newline}");
    let line = if at == text.len() && !text.ends_with('\n') && !text.is_empty()
    {
        format!("{newline}{line}")
    } else {
        line
    };
    Action {
        title: format!("Import `{module}.{name}`"),
        kind: "quickfix",
        edits: vec![((at, at), line)],
    }
}

/// The byte of the lone `|` just before `start..end` over white space,
/// the first inside it, or the one just after it.
fn pipe_before(text: &str, (start, end): (usize, usize)) -> Option<usize> {
    let bytes = text.as_bytes();
    let lone = |at: usize| {
        bytes.get(at) == Some(&b'|')
            && !matches!(bytes.get(at + 1), Some(b'|' | b':' | b'!'))
            && (at == 0 || bytes[at - 1] != b'|')
    };
    let before = text.get(..start)?;
    if let Some(at) = before
        .trim_end()
        .len()
        .checked_sub(1)
        .filter(|at| lone(*at))
    {
        return Some(at);
    }
    let end = end.min(text.len());
    if let Some(at) = (start..end).find(|at| lone(*at)) {
        return Some(at);
    }
    // The value entering the place is before the pipe: the next
    // non-space byte after it.
    let after =
        end + text.get(end..)?.len() - text.get(end..)?.trim_start().len();
    lone(after).then_some(after)
}

/// The last parenthesized group ending a stage: its `(` and `)`.
fn last_group(
    text: &str,
    (start, end): (usize, usize),
) -> Option<(usize, usize)> {
    let stage = text.get(start..end)?;
    let close = start + stage.trim_end().len().checked_sub(1)?;
    if text.as_bytes().get(close) != Some(&b')') {
        return None;
    }
    let mut depth = 0usize;
    for (index, byte) in text[start..=close].bytes().enumerate().rev() {
        match byte {
            b')' => depth += 1,
            b'(' => {
                depth -= 1;
                if depth == 0 {
                    return Some((start + index, close));
                }
            }
            _ => {}
        }
    }
    None
}

/// Each top-level binding without an annotation: its name, the name's
/// span, and its scheme.
fn unannotated(analysis: &Analysis) -> Vec<(String, (usize, usize), String)> {
    let module = &analysis.module;
    module
        .entries
        .iter()
        .filter_map(|entry| {
            let Entry::Line(id) = entry else { return None };
            let ExprKind::Bind {
                pattern,
                annotation: None,
                ..
            } = &module.expr(*id)?.kind
            else {
                return None;
            };
            let PatternKind::Name(name) = &module.pattern(*pattern)?.kind
            else {
                return None;
            };
            let scheme = analysis.typed.binding(*id)?.to_string();
            Some((
                name.segments.join("."),
                (name.span.start, name.span.end),
                scheme,
            ))
        })
        .collect()
}

/// The names a module exports: its `pub` bindings, declarations and
/// types.
fn exports(module: &ast::Module) -> Vec<String> {
    let mut names = Vec::new();
    for entry in &module.entries {
        match entry {
            Entry::Item(item) if item.public => match &item.kind {
                ItemKind::Use { names: imports } => names.extend(
                    imports.iter().map(|name| String::from(name.local())),
                ),
                ItemKind::Type { name, .. }
                | ItemKind::Declare { name, .. } => {
                    names.push(name.segments.join("."));
                }
                ItemKind::Impl { .. } => {}
            },
            Entry::Line(id) => binding_export(module, *id, &mut names),
            Entry::Item(_) => {}
        }
    }
    names
}

fn binding_export(
    module: &ast::Module,
    id: ast::ExprId,
    names: &mut Vec<String>,
) {
    let Some(ExprKind::Bind {
        public, pattern, ..
    }) = module.expr(id).map(|expr| &expr.kind)
    else {
        return;
    };
    let Some(PatternKind::Name(name)) =
        module.pattern(*pattern).map(|pattern| &pattern.kind)
    else {
        return;
    };
    let name = name.segments.join(".");
    names.retain(|known| known != &name);
    if *public {
        names.push(name);
    }
}
