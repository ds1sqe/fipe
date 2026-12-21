//! Rename edits across a document and its importers.
#![deny(clippy::wildcard_enum_match_arm)]

mod imports;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use fipe_ast::ast::PatternKind;
use fipe_base::error::cli;
use fipe_host::display_path;
use fipe_semantic::resolve::Reference;
use lsp_types::{RenameParams, Uri};
use serde_json::{json, Value};

use super::{
    labelled, position, shared, uri, Analysis, Answer, Host, Origin, Server,
    Source, Target,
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

/// Follow the binding named by an import. An explicit alias has its
/// own owner, even when it has the same spelling as the imported name.
fn owner<'a>(
    analysis: &'a Analysis,
    symbol: &rename::Symbol,
) -> Option<&'a Path> {
    match symbol.origin()? {
        Origin::This => {
            if let rename::Symbol::Alias(alias) = symbol {
                if !analysis
                    .resolved
                    .exports
                    .iter()
                    .any(|export| export.span == alias.site)
                {
                    return None;
                }
            }
            analysis.path.as_deref()
        }
        Origin::File(stem) => analysis
            .files
            .iter()
            .find(|file| &file.stem == stem)
            .map(|file| file.path.as_path()),
        Origin::Prelude
        | Origin::Commands
        | Origin::Host(_)
        | Origin::Line(_) => None,
    }
}

/// Pick a single buffer for each path for the whole rename, including
/// imports loaded while analysing another root. The server keeps its
/// documents in URI order, which also settles ties between spellings.
struct OpenScripts<'a> {
    selected: &'a Uri,
    server: &'a Server,
    buffers: BTreeMap<PathBuf, (&'a str, &'a str)>,
    alternate: bool,
}

impl<'a> OpenScripts<'a> {
    fn new(server: &'a Server, selected: &'a Uri) -> Self {
        let mut buffers = BTreeMap::new();
        let mut alternate = false;
        for (address, text) in &server.documents {
            let Some(path) =
                address.parse().ok().and_then(|uri| uri::path(&uri))
            else {
                continue;
            };
            if (address != selected.as_str() && !script(&path))
                || server
                    .declaration_files
                    .iter()
                    .any(|input| input.matches(&path))
            {
                continue;
            }
            // Path comparison ignores redundant separators and dots.
            let path: PathBuf = path.components().collect();
            let Some(standard) = uri::for_edit(&path) else {
                continue;
            };
            let usual = standard.as_str() == address;
            alternate |= !usual;
            let buffer = (address.as_str(), text.as_str());
            let chosen = buffers.entry(path).or_insert(buffer);
            if address == selected.as_str()
                || (chosen.0 != selected.as_str() && usual)
            {
                *chosen = buffer;
            }
        }
        Self {
            selected,
            server,
            buffers,
            alternate,
        }
    }

    /// Both paths saved at initialization belong to the declaration,
    /// even if one ends in .fipe or the latest reload was refused.
    fn declaration_file(&self, path: &Path) -> bool {
        self.server
            .declaration_files
            .iter()
            .any(|item| item.matches(path))
    }

    fn text(&self, path: &Path) -> Option<String> {
        // A client can import the canonical file under another module
        // name. Only the last accepted text belongs to that module.
        if let Some(input) = self
            .server
            .declaration_files
            .iter()
            .find(|item| item.matches(path))
        {
            return self
                .server
                .host
                .source(&input.input.module)
                .map(|(_, text)| text.to_owned());
        }
        self.buffers.get(path).map(|(_, text)| (*text).to_owned())
    }

    fn address(&self, path: Option<&Path>) -> Result<String, PathBuf> {
        let Some(path) = path else {
            return Ok(self.selected.as_str().to_owned());
        };
        if let Some((address, _)) = self.buffers.get(path) {
            return Ok((*address).to_owned());
        }
        uri::for_edit(path)
            .map(|uri| uri.as_str().to_owned())
            .ok_or_else(|| path.to_owned())
    }

    fn analysis(&self) -> Option<Rc<Analysis>> {
        let server = self.server;
        let document = self.selected;
        // Ordinary analyses look up only the URI made from the path.
        // They may even omit an import that exists only in the editor.
        if !self.alternate {
            let cached = server.analyse(document.as_str())?;
            if !cached
                .files
                .iter()
                .any(|file| self.declaration_file(&file.path))
            {
                return Some(cached);
            }
        }
        if server
            .selected_declaration_file(document.as_str())
            .is_some()
        {
            return None;
        }
        let text = server.documents.get(document.as_str())?;
        Some(Rc::new(Analysis::new(
            text,
            uri::path(document).as_deref(),
            &server.host,
            &|path| self.text(path),
        )))
    }
}

struct FileEdits {
    address: Result<String, PathBuf>,
    text: String,
    spans: BTreeSet<(usize, usize)>,
}

#[derive(Default)]
struct Changes {
    files: BTreeMap<Option<PathBuf>, FileEdits>,
    shared_import: bool,
    needs_declaration_file: bool,
}

fn declaration_file_refusal() -> (i64, String) {
    (
        -32803,
        labelled(
            &cli::LSP_RENAME_EXTERNAL,
            "this rename would require changing a selected declaration",
        ),
    )
}

impl Server {
    pub(super) fn rename(&self, params: &RenameParams) -> Answer {
        let position = &params.text_document_position;
        let document = &position.text_document.uri;
        let open = OpenScripts::new(self, document);
        let analysis = open.analysis().ok_or_else(|| {
            (
                -32803,
                labelled(&cli::LSP_DOCUMENT, "rename needs an open script"),
            )
        })?;
        let offset = analysis.on_name(position::offset(
            &analysis.text,
            position.position,
            self.encoding,
        ));
        let reference =
            rename::reference_at(&analysis, offset, Some(&self.host));
        let mixed = reference
            .as_deref()
            .and_then(|r| imports::script_role(&analysis, r));
        let candidate = mixed.or(reference.as_deref());
        let (symbol, old) =
            rename::selected_with_entry(&analysis, offset, candidate)
                .map_err(|(entry, reason)| (-32803, labelled(entry, reason)))?;
        let collect =
            || self.rename_files(&analysis, &symbol, candidate, &open);
        // When one role belongs to the host, identify it before checking
        // the proposed spelling. A host name cannot be renamed at all.
        let mixed_edits = mixed.is_some().then(collect).transpose()?;
        let new = params.new_name.as_str();
        check_replacement(&analysis, offset, &old, new)?;
        let edits = mixed_edits.map_or_else(collect, Ok)?;
        if new != old && edits.needs_declaration_file {
            return Err(declaration_file_refusal());
        }
        if new != old
            && edits.files.values().any(|file| {
                file.address.is_ok() && rename::mentions(&file.text, new)
            })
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
        if edits.shared_import && new != old {
            return Err((
                -32803,
                labelled(
                    &cli::LSP_RENAME_IMPORT,
                    format_args!(
                        "one import needs the name `{old}` for both a type \
                         and a constructor"
                    ),
                ),
            ));
        }
        self.edit_reply(edits, &old, new)
    }

    /// Where the byte `offset` of `text` is, for a message: the file, or
    /// this document when it has no path, then its line and column in
    /// the unit of the client's positions, both counted from 1.
    fn shared_place(
        &self,
        path: Option<&Path>,
        text: &str,
        offset: usize,
    ) -> String {
        let at = position::position(text, offset, self.encoding);
        let file = path.map_or_else(
            || String::from("this document"),
            |path| display_path(path).into_owned(),
        );
        format!(
            "in {file} at line {}, column {}",
            u64::from(at.line) + 1,
            u64::from(at.character) + 1
        )
    }

    /// The edits as the reply. Only a request that would return edits
    /// can find that one of them is a shared field name.
    fn edit_reply(&self, edits: Changes, old: &str, new: &str) -> Answer {
        let mut files = Vec::new();
        for (path, file) in edits.files {
            let address = file.address.as_ref().map_err(|path| {
                (
                    -32803,
                    labelled(
                        &cli::LSP_RENAME_PATH,
                        format_args!(
                            "cannot make an exact file URI for {}",
                            display_path(path)
                        ),
                    ),
                )
            })?;
            files.push((address.clone(), path, file));
        }
        let shared = if new == old {
            None
        } else {
            files.iter().find_map(|(_, path, file)| {
                let start = rename::shared_field(&file.text, &file.spans)?;
                Some(self.shared_place(path.as_deref(), &file.text, start))
            })
        };
        if let Some(place) = shared {
            return Err((
                -32803,
                labelled(
                    &cli::LSP_RENAME_SHORTHAND,
                    format_args!(
                        "cannot replace `{old}` with `{new}`: `{old}` is \
                         also a record field name {place}"
                    ),
                ),
            ));
        }
        let mut changes = serde_json::Map::new();
        for (address, _, file) in files {
            let edits: Vec<Value> = file.spans.iter().map(|span| {
                json!({
                    "range": position::range(&file.text, *span, self.encoding),
                    "newText": new,
                })
            }).collect();
            changes.insert(address, Value::Array(edits));
        }
        Ok(json!({ "changes": changes }))
    }

    /// Group by path before assigning ranges. Only an affected file
    /// needs an editor address, and a shared import may occur in many graphs.
    fn rename_files(
        &self,
        analysis: &Analysis,
        symbol: &rename::Symbol,
        reference: Option<&Reference>,
        open: &OpenScripts<'_>,
    ) -> Result<Changes, (i64, String)> {
        let shared = match symbol {
            rename::Symbol::Target(target) => {
                rename::Symbol::Target(shared(analysis, target))
            }
            rename::Symbol::Alias(_) => symbol.clone(),
        };
        let owner = owner(analysis, &shared);
        let paths = owner.map_or_else(Vec::new, |path| {
            importer_paths(
                path,
                |path| open.buffers.contains_key(path),
                open.buffers.keys().filter(|path| script(path)).cloned(),
                |path| !open.declaration_file(path),
            )
        });
        let others = paths.into_iter().filter(|path| {
            analysis.path.as_ref().is_none_or(|here| {
                path.to_str().is_none() || !uri::same_path(path, here)
            })
        });
        if let Some(mut names) =
            imports::Names::new(analysis, symbol, reference, open)
        {
            self.each_root(others, &|path| open.text(path), |other, _| {
                names.importer(other, open);
            });
            return names.edits(open);
        }
        let mut edits = Changes::default();
        let matching = analysis.rename_matching(&self.host, symbol);
        let mut collect = |root: &Analysis, name: &rename::Symbol| {
            for (source, span) in root.symbol_sites(&self.host, name, matching)
            {
                let (path, text) = match source {
                    Source::This => (root.path.as_deref(), &root.text),
                    Source::File(index) => {
                        let file = &root.files[index];
                        (Some(file.path.as_path()), &file.text)
                    }
                    Source::Host(_) | Source::Prelude => continue,
                };
                // Only a script can bring a selected file into this
                // graph. Every name used by that module must still work.
                if path.is_some_and(|path| open.declaration_file(path)) {
                    edits.needs_declaration_file = true;
                    continue;
                }
                let file = edits
                    .files
                    .entry(path.map(Path::to_owned))
                    .or_insert_with(|| FileEdits {
                        address: open.address(path),
                        text: text.clone(),
                        spans: BTreeSet::new(),
                    });
                file.spans.insert(span);
            }
        };
        collect(analysis, symbol);
        if let Some(owner) = owner {
            self.each_root(others, &|path| open.text(path), |other, _| {
                if let Some(imported) = imported_symbol(other, owner, &shared) {
                    collect(other, &imported);
                }
            });
        }
        Ok(edits)
    }

    /// References in importing graphs, excluding the declaration's document.
    pub(super) fn importers(
        &self,
        document: &Uri,
        symbol: &rename::Symbol,
    ) -> Vec<(Uri, String, (usize, usize))> {
        let Some(path) = uri::path(document) else {
            return Vec::new();
        };
        let open = |path: &Path| self.documents.get(uri::of(path).as_str());
        let paths = importer_paths(
            &path,
            |path| open(path).is_some(),
            self.documents
                .keys()
                .filter_map(|key| uri::path(&key.parse().ok()?)),
            |_| true,
        );
        let mut found = Vec::new();
        self.each_root(
            paths,
            &|path| open(path).cloned(),
            |other, candidate| {
                let Some(imported) = imported_symbol(other, &path, symbol)
                else {
                    return;
                };
                let uri = uri::of(candidate);
                for (source, span) in other.symbol_sites(
                    &self.host,
                    &imported,
                    rename::Matching::References,
                ) {
                    let Some((uri, text)) = self.place(other, &uri, &source)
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
            },
        );
        found
    }

    fn each_root(
        &self,
        candidates: impl IntoIterator<Item = PathBuf>,
        open: &dyn Fn(&Path) -> Option<String>,
        mut visit: impl FnMut(&Analysis, &Path),
    ) {
        for candidate in candidates {
            let Some(text) = open(&candidate)
                .or_else(|| std::fs::read_to_string(&candidate).ok())
            else {
                continue;
            };
            let other =
                Analysis::new(&text, Some(&candidate), &self.host, open);
            visit(&other, &candidate);
        }
    }
}

/// Each root can know a companion by a different module key. Match the
/// owner's path first, then use that graph's key.
fn imported_symbol(
    root: &Analysis,
    owner: &Path,
    symbol: &rename::Symbol,
) -> Option<rename::Symbol> {
    let file = root.files.iter().find(|file| file.path == owner)?;
    Some(symbol.with_origin(Origin::File(file.stem.clone())))
}

fn script(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "fipe")
}

/// Follow companion owners to the root, then examine its source files
/// and the open documents in scope for this operation.
fn importer_paths(
    path: &Path,
    is_open: impl Fn(&Path) -> bool,
    documents: impl Iterator<Item = PathBuf>,
    include: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut root = path.to_path_buf();
    while let Some(directory) = root.parent() {
        let Some(name) = directory.file_name().and_then(|name| name.to_str())
        else {
            break;
        };
        let owner = directory.with_file_name(format!("{name}.fipe"));
        // A selected owner still connects a child to its clients.
        if !owner.is_file() && !is_open(&owner) {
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
        .filter(|other| script(other) && *other != path)
        .collect();
    paths.extend(
        documents.filter(|other| {
            *other != path && other.parent() == Some(directory)
        }),
    );
    paths.sort();
    paths.dedup();
    paths.retain(|path| include(path));
    paths
}
