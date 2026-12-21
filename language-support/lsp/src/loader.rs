//! Module loading, as a host prepares it: the host's declaration files
//! from one directory, and the file modules a document's `use` lines
//! name, each `<stem>.fipe` beside the document.

#![deny(clippy::wildcard_enum_match_arm)]

use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use fipe_ast::ast::Module;
use fipe_base::error::{hst, Entry, Kind};
use fipe_host::display_path;
use fipe_lex::lex::lex;
use fipe_parse::parse::parse_partial;
use fipe_semantic::{decl, resolve};

/// The host's declarations and the sources they came from.
#[derive(Clone, Debug, Default)]
pub struct Host {
    pub declarations: decl::Declarations,
    /// Each declaration file: its namespace (`commands` or a module
    /// name), path and text.
    pub sources: Vec<(String, PathBuf, String)>,
    /// Declaration files that did not load, as words.
    pub errors: Vec<String>,
}

/// One explicitly selected offline declaration source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclarationFile {
    pub module: String,
    pub path: PathBuf,
}

impl DeclarationFile {
    pub(crate) fn context(&self, show: fn(&Path) -> String) -> String {
        format!(
            "declaration file {} ({})",
            decl::visible(&self.module),
            show(&self.path)
        )
    }
}

pub(crate) fn visible_path(path: &Path) -> String {
    decl::visible(&path.to_string_lossy()).into_owned()
}

/// A selected declaration file failed without changing the admitted host.
#[derive(Debug)]
pub struct DeclarationFileError {
    pub input: DeclarationFile,
    pub reason: DeclarationFileProblem,
}

/// Why the editor could not select or reload a declaration file.
/// Only the server checks for differing buffers and a changed target.
///
/// ```
/// use fipe_lsp::loader::{Host, DeclarationFile, DeclarationFileProblem};
/// let input = DeclarationFile { module: "api".into(), path: "local.fipi".into() };
/// let error = Host::default().with_declaration_files(&[input]).unwrap_err();
/// assert!(matches!(error.reason, DeclarationFileProblem::Path));
/// ```
#[derive(Debug)]
pub enum DeclarationFileProblem {
    /// A relative path or a path without the .fipi extension.
    Path,
    Duplicate {
        first: PathBuf,
    },
    Read(io::Error),
    Declarations {
        text: String,
        errors: Vec<decl::Error>,
    },
    /// Two open documents for this selection have different texts on reload.
    Buffers {
        first: String,
        second: String,
    },
    /// On reload the selected path resolves to a different path.
    TargetChanged,
}

impl DeclarationFileError {
    /// The first cause, or none for an empty declaration list.
    ///
    /// ```
    /// use fipe_lsp::loader::{DeclarationFile, DeclarationFileError, DeclarationFileProblem};
    /// let error = DeclarationFileError {
    ///     input: DeclarationFile {
    ///         module: "api".into(),
    ///         path: std::env::temp_dir().join("selected.fipi"),
    ///     },
    ///     reason: DeclarationFileProblem::Buffers {
    ///         first: "file:///selected.fipi".into(),
    ///         second: "file:///source.fipi".into(),
    ///     },
    /// };
    /// assert_eq!(error.entry().unwrap().code, "host.interface-buffers");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> Option<&'static Entry> {
        match &self.reason {
            DeclarationFileProblem::Path => Some(&hst::INTERFACE_PATH),
            DeclarationFileProblem::Duplicate { .. } => {
                Some(&hst::INTERFACE_DUPLICATE)
            }
            DeclarationFileProblem::Read(_) => Some(&hst::INTERFACE_READ),
            DeclarationFileProblem::Declarations { errors, .. } => {
                match errors.as_slice().first() {
                    Some(error) => Some(error.reason.entry()),
                    None => None,
                }
            }
            DeclarationFileProblem::Buffers { .. } => {
                Some(&hst::INTERFACE_BUFFERS)
            }
            DeclarationFileProblem::TargetChanged => {
                Some(&hst::INTERFACE_TARGET)
            }
        }
    }

    /// The kind of the first cause, if present.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_lsp::loader::{DeclarationFile, DeclarationFileError, DeclarationFileProblem};
    /// let error = DeclarationFileError {
    ///     input: DeclarationFile {
    ///         module: "api".into(),
    ///         path: std::env::temp_dir().join("selected.fipi"),
    ///     },
    ///     reason: DeclarationFileProblem::TargetChanged,
    /// };
    /// assert_eq!(error.kind(), Some(Kind::Refused));
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Option<Kind> {
        match self.entry() {
            Some(entry) => Some(entry.kind),
            None => None,
        }
    }

    /// Ordinary documents get one notice for the whole selection.
    pub(crate) fn notice(&self) -> Option<(&'static Entry, String)> {
        let entry = self.entry()?;
        if let DeclarationFileProblem::Declarations { text, errors } =
            &self.reason
        {
            let (first, rest) = errors.split_first()?;
            if !rest.is_empty() {
                let detail = declaration_message(first, text, None);
                let count = rest.len();
                return Some((
                    entry,
                    format!(
                        "{}: {detail} (and {count} more)",
                        self.input.context(visible_path)
                    ),
                ));
            }
        }
        Some((entry, self.to_string()))
    }
}

fn declaration_message(
    error: &decl::Error,
    text: &str,
    path: Option<&Path>,
) -> String {
    let (site, message) = error.diagnostic(text);
    let path = path.map(display_path);
    let Some(span) = site else {
        return match path {
            Some(path) => format!("{path}: {message}"),
            None => message,
        };
    };
    let prefix = path.map_or_else(String::new, |path| format!("{path}:"));
    let at = crate::position::position(
        text,
        span.start,
        crate::position::Encoding::Utf8,
    );
    format!(
        "{prefix}{}:{}: {message}",
        u64::from(at.line) + 1,
        u64::from(at.character) + 1
    )
}

/// The selected source and its labelled problem or declaration list.
///
/// ```
/// use fipe_lsp::loader::{Host, DeclarationFile};
/// let input = DeclarationFile { module: "api".into(), path: "local.fipi".into() };
/// let error = Host::default().with_declaration_files(&[input]).unwrap_err();
/// assert_eq!(error.to_string(),
///     "declaration file api (local.fipi): error[HST020] host.interface-path: expected an absolute .fipi filesystem path");
/// ```
impl fmt::Display for DeclarationFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_with_paths(f, visible_path)
    }
}

impl DeclarationFileError {
    /// Keep published details as written. Initialization lists spell out
    /// literal backslashes so two different paths stay distinguishable.
    pub(crate) fn refusal(&self) -> String {
        fmt::from_fn(|f| {
            self.write_with_paths(f, |path| display_path(path).into_owned())
        })
        .to_string()
    }

    fn write_with_paths(
        &self,
        f: &mut fmt::Formatter<'_>,
        show: fn(&Path) -> String,
    ) -> fmt::Result {
        write!(f, "{}: ", self.input.context(show))?;
        let Some(entry) = self.entry() else {
            return Ok(());
        };
        if !matches!(self.reason, DeclarationFileProblem::Declarations { .. }) {
            write!(f, "{}: ", entry.label())?;
        }
        match &self.reason {
            DeclarationFileProblem::Path => {
                f.write_str("expected an absolute .fipi filesystem path")
            }
            DeclarationFileProblem::Duplicate { first } => write!(
                f,
                "duplicate module; first selected from {}",
                show(first)
            ),
            DeclarationFileProblem::Read(error) => {
                write!(f, "cannot read: {}", decl::visible(&error.to_string()))
            }
            DeclarationFileProblem::Buffers { first, second } => write!(
                f,
                "ambiguous declaration file buffers {} and {}",
                decl::visible(first),
                decl::visible(second)
            ),
            DeclarationFileProblem::TargetChanged => f.write_str(
                "selected target changed; start a new server to select it",
            ),
            DeclarationFileProblem::Declarations { text, errors } => {
                for (index, error) in errors.iter().enumerate() {
                    if index != 0 {
                        f.write_str("; ")?;
                    }
                    f.write_str(&declaration_message(error, text, None))?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for DeclarationFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.reason {
            DeclarationFileProblem::Read(error) => Some(error),
            DeclarationFileProblem::Path
            | DeclarationFileProblem::Duplicate { .. }
            | DeclarationFileProblem::Declarations { .. }
            | DeclarationFileProblem::Buffers { .. }
            | DeclarationFileProblem::TargetChanged => None,
        }
    }
}

impl Host {
    /// Add explicit `.fipi` inputs as one immutable snapshot, in dependency order.
    ///
    /// # Errors
    /// Invalid identities/paths, duplicate selected modules, read or declaration errors.
    /// The original host remains unchanged on every failure.
    pub fn with_declaration_files(
        &self,
        inputs: &[DeclarationFile],
    ) -> Result<Self, DeclarationFileError> {
        self.with_declaration_files_open(inputs, &|_| None)
    }

    /// Stage declaration files using open text before disk, preserving selected source paths.
    ///
    /// # Errors
    /// The same identity, duplicate, read and declaration failures as `with_declaration_files`.
    pub fn with_declaration_files_open(
        &self,
        inputs: &[DeclarationFile],
        open: &dyn Fn(&Path) -> Option<String>,
    ) -> Result<Self, DeclarationFileError> {
        for (index, input) in inputs.iter().enumerate() {
            let fail = |reason| DeclarationFileError {
                input: input.clone(),
                reason,
            };
            if !input.path.is_absolute()
                || input.path.extension().is_none_or(|ext| ext != "fipi")
            {
                return Err(fail(DeclarationFileProblem::Path));
            }
            decl::Declarations::new()
                .module(&input.module, "")
                .map_err(|errors| {
                    fail(DeclarationFileProblem::Declarations {
                        text: String::new(),
                        errors,
                    })
                })?;
            let first = self
                .sources
                .iter()
                .map(|(name, path, _)| (name, path))
                .chain(
                    inputs[..index]
                        .iter()
                        .map(|prior| (&prior.module, &prior.path)),
                )
                .find(|(name, _)| **name == input.module);
            if let Some((_, first)) = first {
                return Err(fail(DeclarationFileProblem::Duplicate {
                    first: first.clone(),
                }));
            }
        }
        let mut candidate = self.clone();
        for input in inputs {
            let text = open(&input.path)
                .map_or_else(|| fs::read_to_string(&input.path), Ok)
                .map_err(|error| DeclarationFileError {
                    input: input.clone(),
                    reason: DeclarationFileProblem::Read(error),
                })?;
            candidate
                .declarations
                .module(&input.module, &text)
                .map_err(|errors| DeclarationFileError {
                    input: input.clone(),
                    reason: DeclarationFileProblem::Declarations {
                        text: text.clone(),
                        errors,
                    },
                })?;
            candidate.sources.push((
                input.module.clone(),
                input.path.clone(),
                text,
            ));
        }
        Ok(candidate)
    }
    /// The path and text of the declaration file of `namespace`.
    #[must_use]
    pub fn source(&self, namespace: &str) -> Option<(&Path, &str)> {
        self.sources
            .iter()
            .find(|(name, _, _)| name == namespace)
            .map(|(_, path, text)| (path.as_path(), text.as_str()))
    }
}

/// Load the declarations in `dir`, or just the prelude with no directory.
///
/// The file `commands.fipe` defines the command namespace and each other
/// `<name>.fipe` defines a host module. Check [`Host::errors`] for problems
/// with the directory or its declarations.
///
/// ```
/// use fipe_lsp::loader::host;
/// let file = std::env::current_exe().unwrap();
/// let loaded = host(Some(&file));
/// assert_eq!(loaded.errors.len(), 1);
/// assert!(loaded.errors[0].contains("error[HST019] host.configuration:"));
/// ```
#[must_use]
pub fn host(dir: Option<&Path>) -> Host {
    let mut host = Host::default();
    let Some(dir) = dir else { return host };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            host.errors.push(host_message(
                dir,
                format_args!("cannot enumerate: {error}"),
            ));
            return host;
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                host.errors.push(host_message(
                    dir,
                    format_args!("cannot read directory entry: {error}"),
                ));
                continue;
            }
        };
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "fipe") {
            continue;
        }
        if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
            names.push(name.to_owned());
        } else {
            host.errors
                .push(host_message(&path, "invalid module filename"));
        }
    }
    names.sort();
    // The command namespace first, as a host declares it.
    names.sort_by_key(|name| name != "commands");
    for name in names {
        let path = dir.join(format!("{name}.fipe"));
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                host.errors.push(host_message(
                    &path,
                    format_args!("cannot read: {error}"),
                ));
                continue;
            }
        };
        let loaded = if name == "commands" {
            host.declarations.commands(&text)
        } else {
            host.declarations.module(&name, &text)
        };
        if let Err(errors) = loaded {
            for error in errors {
                host.errors.push(declaration_message(
                    &error,
                    &text,
                    Some(&path),
                ));
            }
        }
        host.sources.push((name, path, text));
    }
    host
}

fn host_message(path: &Path, reason: impl fmt::Display) -> String {
    format!(
        "{}: {}",
        display_path(path),
        crate::labelled(&hst::CONFIGURATION, reason)
    )
}

/// A file module a document uses.
#[derive(Debug)]
pub struct File {
    pub stem: String,
    pub path: PathBuf,
    pub text: String,
    pub module: Module,
    /// A selected source that exists but could not be read; it blocks fallback.
    pub read_error: Option<String>,
}

/// The stems the `use` lines of `module` name, with each name's span.
pub fn uses(module: &Module) -> impl Iterator<Item = (String, (usize, usize))> {
    resolve::imported_modules(module)
        .into_iter()
        .map(|(root, span)| (root, (span.start, span.end)))
}

/// The file modules `module` reaches from the entry document at `path`.
///
/// Bare file roots are beside that document; `self.child` selects only
/// the owning file's companion directory, recursively.
///
/// `open` overrides disk text. Missing files remain unresolved; selected
/// unreadable files carry a read error and never select another source.
pub fn files(
    path: &Path,
    module: &Module,
    declarations: &decl::Declarations,
    open: &dyn Fn(&Path) -> Option<String>,
) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let home = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut pending = vec![(
        home,
        path.to_path_buf(),
        uses(module).map(|(root, _)| root).collect::<Vec<_>>(),
    )];
    while let Some((owner, path, roots)) = pending.pop() {
        for root in roots {
            if !root.starts_with("self.")
                && declarations.get_module(&root).is_some()
            {
                continue;
            }
            let path = root.strip_prefix("self.").map_or_else(
                || directory.join(format!("{root}.fipe")),
                |child| path.with_extension("").join(format!("{child}.fipe")),
            );
            let Some(stem) = resolve::module_key(Some(&owner), &root) else {
                continue;
            };
            let (text, read_error) = if let Some(text) = open(&path) {
                (text, None)
            } else if path.exists() {
                match fs::read_to_string(&path) {
                    Ok(text) => (text, None),
                    Err(error) => (String::new(), Some(error.to_string())),
                }
            } else {
                continue;
            };
            if files.iter().any(|file| file.stem == stem) {
                continue;
            }
            let module = parse_partial(lex(&text));
            pending.push((
                stem.clone(),
                path.clone(),
                uses(&module).map(|(root, _)| root).collect(),
            ));
            files.push(File {
                stem,
                path,
                text,
                module,
                read_error,
            });
        }
    }
    files
}
