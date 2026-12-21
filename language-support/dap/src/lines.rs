//! Sources and positions: the text of each namespace a span may be in,
//! byte offsets as one-based lines and scalar columns, and the pipe
//! marks of a program, each with the column a stage breakpoint names.
use fipe_base::token::{Source, Span};
use fipe_hir::hir::{Kind, Tables};
use fipe_semantic::{decl, resolve::Origin};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// One source a span may be in: a namespace's name, its file when it
/// has one, and its text.
#[derive(Clone, Debug)]
pub struct File {
    pub name: String,
    pub path: Option<PathBuf>,
    pub text: String,
}

/// A namespace's text and the file to open, if any.
pub(crate) struct Site<'a> {
    pub text: &'a str,
    pub path: Option<&'a Path>,
}

/// The sources of a launched program, by namespace name.
#[derive(Clone, Debug, Default)]
pub struct Files {
    entries: Vec<File>,
    origins: BTreeMap<Origin, usize>,
    /// The installed program's namespace indices mapped once at launch.
    slots: Vec<Option<usize>>,
}

impl Files {
    /// Add a source.
    pub fn push(&mut self, name: &str, path: Option<PathBuf>, text: String) {
        self.entries.push(File {
            name: name.to_string(),
            path,
            text,
        });
    }

    /// Register a source by origin. Registering the same origin again
    /// replaces its path and text together.
    ///
    /// ```
    /// use fipe_dap::lines::Files;
    /// use fipe_semantic::resolve::Origin;
    /// use std::path::Path;
    /// let mut files = Files::default();
    /// let first = Path::new("first.fipe");
    /// let current = Path::new("owner.fipe");
    /// files.push_origin(Origin::This, Some(first.into()), "1".into());
    /// files.push_origin(Origin::This, Some(current.into()), "\n42".into());
    /// assert_eq!(files.source(&Origin::This), Some(("main", "\n42")));
    /// assert_eq!(files.named(first), None);
    /// assert_eq!(files.named(current), Some("main"));
    /// assert_eq!(files.position("main", 1), (2, 1));
    /// ```
    pub fn push_origin(
        &mut self,
        origin: Origin,
        path: Option<PathBuf>,
        text: String,
    ) {
        if let Some(&slot) = self.origins.get(&origin) {
            let file = &mut self.entries[slot];
            file.path = path;
            file.text = text;
            return;
        }
        let name = match &origin {
            Origin::This => String::from("main"),
            Origin::Prelude => String::from("prelude"),
            Origin::Commands => String::from("commands"),
            Origin::File(name) | Origin::Host(name) => name.clone(),
            Origin::Line(line) => format!("line {}", line + 1),
        };
        let index = self.entries.len();
        self.push(&name, path, text);
        self.origins.insert(origin, index);
    }

    /// Exact source label and text for diagnostics, without display-name guessing.
    #[must_use]
    pub fn source(&self, origin: &Origin) -> Option<(&str, &str)> {
        if *origin == Origin::Prelude {
            return Some(("prelude", decl::prelude_source()));
        }
        let file = self.entries.get(*self.origins.get(origin)?)?;
        Some((&file.name, &file.text))
    }

    pub(crate) fn install(&mut self, tables: &Tables) {
        self.slots = (0..tables.namespaces.len())
            .map(|index| self.find_slot(tables, index))
            .collect();
    }

    /// File slots distinguish sources with the same display name. A
    /// built-in prelude never belongs to a local file named prelude.
    pub(crate) fn slot(&self, tables: &Tables, index: usize) -> Option<usize> {
        self.slots
            .get(index)
            .copied()
            .unwrap_or_else(|| self.find_slot(tables, index))
    }

    fn find_slot(&self, tables: &Tables, index: usize) -> Option<usize> {
        if tables.prelude_namespace == Some(index) {
            return None;
        }
        let name = &tables.namespaces[index];
        let origin = if tables.is_file_namespace(index) {
            Origin::File(name.clone())
        } else if tables.is_entry_namespace(index) {
            Origin::This
        } else if name == "commands" {
            Origin::Commands
        } else {
            Origin::Host(name.clone())
        };
        self.origins.get(&origin).copied().or_else(|| {
            // A caller can also supply a source by name alone with push.
            // Never use a source registered under a different origin.
            self.entries.iter().enumerate().position(|(slot, file)| {
                file.name == *name && !self.origins.values().any(|&i| i == slot)
            })
        })
    }

    /// The source of this namespace, including texts with no local path.
    pub(crate) fn site(
        &self,
        tables: &Tables,
        index: usize,
    ) -> Option<Site<'_>> {
        if tables.prelude_namespace == Some(index) {
            return Some(Site {
                text: decl::prelude_source(),
                path: None,
            });
        }
        let file = &self.entries[self.slot(tables, index)?];
        Some(Site {
            text: &file.text,
            path: file.path.as_deref(),
        })
    }

    pub(crate) fn at(&self, tables: &Tables, index: usize) -> Source<'_> {
        Source::new(self.site(tables, index).map_or("", |site| site.text))
    }

    /// The first source with this display name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&File> {
        self.entries.iter().find(|file| file.name == name)
    }

    /// The text of a namespace, empty when unknown.
    #[must_use]
    pub fn text(&self, name: &str) -> &str {
        if name == "prelude" {
            return decl::prelude_source();
        }
        self.get(name).map_or("", |file| file.text.as_str())
    }

    /// The namespace whose file is `path`.
    ///
    /// ```
    /// use fipe_dap::lines::Files;
    /// let mut files = Files::default();
    /// let path = std::path::Path::new("owner.fipe");
    /// files.push("main", Some(path.into()), "42".into());
    /// assert_eq!(files.named(path), Some("main"));
    /// ```
    #[must_use]
    pub fn named(&self, path: &Path) -> Option<&str> {
        self.path_slot(path)
            .map(|slot| self.entries[slot].name.as_str())
    }

    pub(crate) fn path_slot(&self, path: &Path) -> Option<usize> {
        self.entries.iter().position(|file| {
            file.path.as_deref().is_some_and(|own| same(own, path))
        })
    }

    /// The line and column of `offset` in a namespace's text.
    #[must_use]
    pub fn position(&self, name: &str, offset: usize) -> (usize, usize) {
        Source::new(self.text(name)).line_col(offset)
    }

    /// The exact text of a span in a namespace.
    #[must_use]
    pub fn slice(&self, name: &str, span: Span) -> Option<&str> {
        Source::new(self.text(name)).slice(span)
    }
}

/// Two paths name one file: equal, or equal once made canonical.
fn same(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
}

/// A pipe of the program: its node, the node on its left, its stage
/// (the right side of `||` and `&&`), its mark and where the mark is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pipe {
    pub node: usize,
    pub left: usize,
    pub stage: usize,
    pub mark: &'static str,
    pub namespace: usize,
    pub line: usize,
    pub column: usize,
}

impl Pipe {
    /// Whether the stage runs on a left value on this side: `|` always;
    /// `|:` and `&&` on the good side; `|!` and `||` on the other.
    #[must_use]
    pub fn runs(&self, good: bool) -> bool {
        match self.mark {
            "|" => true,
            "|:" | "&&" => good,
            _ => !good,
        }
    }
}

/// Every pipe of the tables whose mark is found in its source, in node
/// order.
///
/// ```
/// use fipe_dap::lines::{Files, pipes};
/// use fipe_hir::hir::Tables;
/// assert!(pipes(&Tables::default(), &Files::default()).is_empty());
/// ```
#[must_use]
pub fn pipes(tables: &Tables, files: &Files) -> Vec<Pipe> {
    let mut pipes = Vec::new();
    for (node, entry) in tables.nodes.iter().enumerate() {
        let (left, stage, mark) = match entry.kind {
            Kind::Pipe { left, stage } => (left, stage, "|"),
            Kind::Marked {
                good, left, stage, ..
            } => (left, stage, if good { "|:" } else { "|!" }),
            Kind::Or { left, right, .. } => (left, right, "||"),
            Kind::And { left, right, .. } => (left, right, "&&"),
            _ => continue,
        };
        let Some(site) = files.site(tables, entry.namespace) else {
            continue;
        };
        let text = site.text;
        let from = tables.nodes[left].span.end;
        let to = tables.nodes[stage].span.start;
        let Some(between) = text.get(from..to) else {
            continue;
        };
        let Some(at) = between.find(mark) else {
            continue;
        };
        let (line, column) = Source::new(text).line_col(from + at);
        pipes.push(Pipe {
            node,
            left,
            stage,
            mark,
            namespace: entry.namespace,
            line,
            column,
        });
    }
    pipes
}

/// The pipe a node belongs to: the pipe itself, or the innermost pipe
/// whose stage holds the node's start, in the node's namespace.
#[must_use]
pub fn pipe_of<'a>(
    node: usize,
    tables: &Tables,
    pipes: &'a [Pipe],
) -> Option<&'a Pipe> {
    if let Some(pipe) = pipes.iter().find(|pipe| pipe.node == node) {
        return Some(pipe);
    }
    let entry = &tables.nodes[node];
    let at = entry.span.start;
    pipes
        .iter()
        .filter(|pipe| {
            let stage = tables.nodes[pipe.stage].span;
            pipe.namespace == entry.namespace
                && stage.start <= at
                && at < stage.end.max(stage.start + 1)
        })
        .min_by_key(|pipe| {
            let stage = tables.nodes[pipe.stage].span;
            stage.end - stage.start
        })
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
