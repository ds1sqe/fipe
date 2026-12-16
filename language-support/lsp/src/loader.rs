//! Module loading, as a host prepares it: the host's declaration files
//! from one directory, and the file modules a document's `use` lines
//! name, each `<stem>.fipe` beside the document.

use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use fipe_ast::ast::Module;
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
pub struct Interface {
    pub module: String,
    pub path: PathBuf,
}

/// A selected interface failed without changing the admitted host.
#[derive(Debug)]
pub struct InterfaceError {
    pub input: Interface,
    pub reason: InterfaceProblem,
}

#[derive(Debug)]
pub enum InterfaceProblem {
    Invalid(&'static str),
    Duplicate {
        first: PathBuf,
    },
    Read(io::Error),
    Declarations {
        text: String,
        errors: Vec<decl::Error>,
    },
}

fn declaration_message(
    error: &decl::Error,
    text: &str,
    path: Option<&Path>,
) -> String {
    let (site, message) = error.diagnostic(text);
    let path = path.map(|p| decl::visible(&p.to_string_lossy()).into_owned());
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

impl fmt::Display for InterfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "interface {} ({}): ",
            decl::visible(&self.input.module),
            decl::visible(&self.input.path.to_string_lossy())
        )?;
        match &self.reason {
            InterfaceProblem::Invalid(reason) => f.write_str(reason),
            InterfaceProblem::Duplicate { first } => write!(
                f,
                "duplicate module; first selected from {}",
                first.display()
            ),
            InterfaceProblem::Read(error) => write!(f, "cannot read: {error}"),
            InterfaceProblem::Declarations { text, errors } => {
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

impl std::error::Error for InterfaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.reason {
            InterfaceProblem::Read(error) => Some(error),
            _ => None,
        }
    }
}

impl Host {
    /// Add explicit `.fipi` inputs as one immutable snapshot, in dependency order.
    ///
    /// # Errors
    /// Invalid identities/paths, duplicate selected modules, read or declaration errors.
    /// The original host remains unchanged on every failure.
    pub fn with_interfaces(
        &self,
        inputs: &[Interface],
    ) -> Result<Self, InterfaceError> {
        self.with_interfaces_open(inputs, &|_| None)
    }

    /// Stage interfaces using open text before disk, preserving selected source paths.
    ///
    /// # Errors
    /// The same identity, duplicate, read and declaration failures as `with_interfaces`.
    pub fn with_interfaces_open(
        &self,
        inputs: &[Interface],
        open: &dyn Fn(&Path) -> Option<String>,
    ) -> Result<Self, InterfaceError> {
        for (index, input) in inputs.iter().enumerate() {
            let fail = |reason| InterfaceError {
                input: input.clone(),
                reason,
            };
            if !input.path.is_absolute()
                || input.path.extension().is_none_or(|ext| ext != "fipi")
            {
                return Err(fail(InterfaceProblem::Invalid(
                    "expected an absolute .fipi filesystem path",
                )));
            }
            decl::Declarations::new()
                .module(&input.module, "")
                .map_err(|errors| {
                    fail(InterfaceProblem::Declarations {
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
                return Err(fail(InterfaceProblem::Duplicate {
                    first: first.clone(),
                }));
            }
        }
        let mut candidate = self.clone();
        for input in inputs {
            let text = open(&input.path)
                .map_or_else(|| fs::read_to_string(&input.path), Ok)
                .map_err(|error| InterfaceError {
                    input: input.clone(),
                    reason: InterfaceProblem::Read(error),
                })?;
            candidate
                .declarations
                .module(&input.module, &text)
                .map_err(|errors| InterfaceError {
                    input: input.clone(),
                    reason: InterfaceProblem::Declarations {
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

/// Load the declaration files of `dir`: `commands.fipe` is the command
/// namespace, every other `<name>.fipe` the host module `name`. With no
/// directory, the prelude alone.
#[must_use]
pub fn host(dir: Option<&Path>) -> Host {
    let mut host = Host::default();
    let Some(dir) = dir else { return host };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            host.errors
                .push(format!("{}: cannot enumerate: {error}", dir.display()));
            return host;
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                host.errors.push(format!(
                    "{}: cannot read directory entry: {error}",
                    dir.display()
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
                .push(format!("{}: invalid module filename", path.display()));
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
                host.errors
                    .push(format!("{}: cannot read: {error}", path.display()));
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
