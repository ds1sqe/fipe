//! Rename edits across a document and its importers.
#![deny(clippy::wildcard_enum_match_arm)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fipe_ast::ast::PatternKind;
use fipe_base::error::cli;
use lsp_types::{RenameParams, Uri};
use serde_json::{json, Value};

use super::{
    labelled, origin, position, shared, uri, Analysis, Answer, Host, Origin,
    Server, Source, Target,
};
use crate::actions::rename;

/// Check the replacement in the selected file before looking up importers.
fn check_replacement(
    analysis: &Analysis,
    offset: usize,
    old: &str,
    new: &str,
) -> Result<(), (i64, String)> {
    if !rename::valid(old, new) {
        return Err((
            -32602,
            labelled(
                &cli::LSP_RENAME_NAME,
                format_args!(
                    "cannot replace `{old}` with `{new}`: expected one name \
                     with the same initial case"
                ),
            ),
        ));
    }
    if new == "self"
        && analysis.reference_at(offset).is_some_and(|reference| {
            reference.alias.is_some()
                && matches!(reference.target, Target::Module(_))
        })
    {
        return Err((
            -32602,
            labelled(
                &cli::LSP_RENAME_SELF,
                "`self` is reserved for child import roots",
            ),
        ));
    }
    // A name already written in the file might be captured or
    // shadow what the renamed name meant.
    if new != old && analysis.mentions(new) {
        return Err((
            -32602,
            labelled(
                &cli::LSP_RENAME_CONFLICT,
                format_args!("`{new}` is already used in this file"),
            ),
        ));
    }
    Ok(())
}

/// Only a name pattern becomes a wildcard. An explicit import alias
/// and the name of a parameter with a default still bind `_`.
fn binds_in_pattern(
    analysis: &Analysis,
    host: &Host,
    symbol: &rename::Symbol,
) -> bool {
    let rename::Symbol::Target(target) = symbol else {
        return false;
    };
    analysis
        .definition(host, target)
        .into_iter()
        .any(|(source, site)| {
            let module = match source {
                Source::This => &analysis.module,
                Source::File(index) => &analysis.files[index].module,
                Source::Host(_) | Source::Prelude => return false,
            };
            module.patterns.iter().any(|pattern| {
                (pattern.span.start, pattern.span.end) == site
                    && matches!(pattern.kind, PatternKind::Name(_))
            })
        })
}

impl Server {
    /// An open document's text, or the disk's.
    fn text_of(&self, path: &Path) -> Option<String> {
        self.documents
            .get(uri::of(path).as_str())
            .cloned()
            .or_else(|| std::fs::read_to_string(path).ok())
    }

    pub(super) fn rename(&self, params: &RenameParams) -> Answer {
        let position = &params.text_document_position;
        let (analysis, offset) = self.at(position).ok_or_else(|| {
            (
                -32803,
                labelled(&cli::LSP_DOCUMENT, "rename needs an open script"),
            )
        })?;
        let (symbol, old) = rename::selected_with_entry(&analysis, offset)
            .map_err(|(entry, reason)| (-32803, labelled(entry, reason)))?;
        let new = params.new_name.as_str();
        check_replacement(&analysis, offset, &old, new)?;
        let document = &position.text_document.uri;
        // Each edited document's URI, text and the spans to replace.
        let mut edits: BTreeMap<String, (String, Vec<(usize, usize)>)> =
            BTreeMap::new();
        let mut add = |uri: &Uri, text: &str, span: Option<(usize, usize)>| {
            let Some(span) = span else { return };
            let entry = edits
                .entry(uri.as_str().to_string())
                .or_insert_with(|| (String::from(text), Vec::new()));
            if !entry.1.contains(&span) {
                entry.1.push(span);
            }
        };
        for (source, span) in analysis.rename_references(&self.host, &symbol) {
            if let Some((uri, text)) = self.place(&analysis, document, &source)
            {
                add(&uri, text, Some(span));
            }
        }
        // The document's own `use` segments are among the references.
        let shared = match &symbol {
            rename::Symbol::Target(target) => {
                rename::Symbol::Target(shared(&analysis, target))
            }
            rename::Symbol::Alias(_) => symbol.clone(),
        };
        let own = match &shared {
            rename::Symbol::Target(target) => {
                matches!(origin(target), Some(Origin::This))
            }
            rename::Symbol::Alias(alias) => {
                alias.origin == Origin::This
                    && analysis
                        .resolved
                        .exports
                        .iter()
                        .any(|export| export.span == alias.site)
            }
        };
        if own {
            for (uri, text, span) in self.importers(document, &shared) {
                add(&uri, &text, Some(span));
            }
        }
        if new != old
            && edits.values().any(|(text, _)| rename::mentions(text, new))
        {
            return Err((
                -32602,
                labelled(
                    &cli::LSP_RENAME_CONFLICT,
                    format_args!("`{new}` is already used in an affected file"),
                ),
            ));
        }
        if new == "_" && binds_in_pattern(&analysis, &self.host, &symbol) {
            return Err((
                -32602,
                labelled(
                    &cli::LSP_RENAME_DISCARD,
                    format_args!(
                        "cannot replace `{old}` with `_`: `_` binds no name here"
                    ),
                ),
            ));
        }
        let changes: serde_json::Map<String, Value> = edits
            .into_iter()
            .map(|(uri, (text, mut spans))| {
                spans.sort_unstable();
                let edits: Vec<Value> = spans
                    .iter()
                    .map(|span| {
                        json!({
                            "range": position::range(&text, *span, self.encoding),
                            "newText": new,
                        })
                    })
                    .collect();
                (uri, Value::Array(edits))
            })
            .collect();
        Ok(json!({ "changes": changes }))
    }

    /// Editable uses in the root documents and their imported module graphs.
    pub(super) fn importers(
        &self,
        document: &Uri,
        symbol: &rename::Symbol,
    ) -> Vec<(Uri, String, (usize, usize))> {
        let Some(path) = uri::path(document) else {
            return Vec::new();
        };
        let open =
            |path: &Path| self.documents.get(uri::of(path).as_str()).cloned();
        let mut found = Vec::new();
        for candidate in self.importer_paths(&path) {
            let Some(text) = self.text_of(&candidate) else {
                continue;
            };
            let other =
                Analysis::new(&text, Some(&candidate), &self.host, &open);
            let Some(file) = other.files.iter().find(|file| file.path == path)
            else {
                continue;
            };
            let imported = symbol.with_origin(Origin::File(file.stem.clone()));
            let uri = uri::of(&candidate);
            for (source, span) in other.rename_references(&self.host, &imported)
            {
                let Some((uri, text)) = self.place(&other, &uri, &source)
                else {
                    continue;
                };
                if uri == *document {
                    continue;
                }
                let place = (uri, text.to_owned(), span);
                if !found.contains(&place) {
                    found.push(place);
                }
            }
        }
        found
    }

    /// Follow companion owners to the root, then examine only its source files.
    fn importer_paths(&self, path: &Path) -> Vec<PathBuf> {
        let mut root = path.to_path_buf();
        while let Some(directory) = root.parent() {
            let Some(name) =
                directory.file_name().and_then(|name| name.to_str())
            else {
                break;
            };
            let owner = directory.with_file_name(format!("{name}.fipe"));
            if !owner.is_file()
                && !self.documents.contains_key(uri::of(&owner).as_str())
            {
                break;
            }
            root = owner;
        }
        let Some(directory) = root.parent() else {
            return Vec::new();
        };
        let mut paths: Vec<_> = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|other| {
                other
                    .extension()
                    .is_some_and(|extension| extension == "fipe")
                    && *other != path
            })
            .collect();
        paths.extend(self.documents.keys().filter_map(|document| {
            let document = document.parse().ok()?;
            let other = uri::path(&document)?;
            (other != path && other.parent() == Some(directory))
                .then_some(other)
        }));
        paths.sort();
        paths.dedup();
        paths
    }
}
