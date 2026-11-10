//! A script and the file modules it `use`s, read, checked against the
//! std host's declarations and compiled.
use fipe::{
    admission::{Executable, Limits, PrepareError, ProducerLimits},
    ast::{Entry, Module},
    check,
    lex::lex,
    mir::Program,
    parse::parse,
    token::{Source, Span},
};
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

/// A checked, compiled script.
#[derive(Debug)]
pub struct Script {
    pub program: Program,
    /// The source of each namespace a Fault may name: `main`, then each
    /// file module by its stem.
    pub sources: Vec<(String, String)>,
}

/// A script checked for the guarded runtime: its [`Executable`], as
/// [`Executable::check_script`] produces it, run by
/// [`Host::run`](crate::Host::run).
pub struct CheckedScript {
    pub(crate) executable: Executable,
    /// The source of each namespace a Fault may name, as [`Script::sources`].
    pub sources: Vec<(String, String)>,
    /// The line and column of the entry's last line, where a refused
    /// run is located, as the legacy run locates it at the main line.
    pub(crate) last_line: (usize, usize),
    /// The entry's path as it was read, where a gate refusal is located.
    pub(crate) path: PathBuf,
}

/// A diagnostic located in the file it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.path.display(),
            self.line,
            self.column,
            self.message
        )
    }
}

/// Why a script cannot run.
#[derive(Debug)]
pub enum LoadError {
    /// A file that cannot be read.
    Read { path: PathBuf, error: io::Error },
    /// The script or a module it uses does not check.
    Check(Vec<Diagnostic>),
    /// The guarded producer refused the script ([`load_checked`] only):
    /// invalid host declarations or an exceeded producer limit.
    Prepare(PrepareError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, error } => {
                write!(f, "{}: cannot read: {error}", path.display())
            }
            Self::Check(diagnostics) => {
                for (at, diagnostic) in diagnostics.iter().enumerate() {
                    if at > 0 {
                        f.write_str("\n")?;
                    }
                    write!(f, "{diagnostic}")?;
                }
                Ok(())
            }
            Self::Prepare(error) => {
                write!(f, "the script cannot be prepared: {error:?}")
            }
        }
    }
}

impl std::error::Error for LoadError {}

/// A file read and parsed: its path, text and module.
#[derive(Clone, Debug)]
pub struct File {
    stem: String,
    path: PathBuf,
    text: String,
}

/// Load a script and its imports, check against the std host, and compile it.
///
/// Bare file roots are beside the entry script; `self.child` selects
/// only the owning file's adjacent same-name directory. Host modules
/// remain bare roots and do not intercept explicit child imports.
///
/// # Errors
/// [`LoadError`] when a file cannot be read or the unit does not
/// check.
pub fn load(path: &Path) -> Result<Script, LoadError> {
    let graph = Graph::read(path)?;
    let unit = check::check_at(
        &graph.main,
        &crate::declarations(),
        &graph.modules,
        check::Options::default(),
        Some(&graph.home),
    )
    .map_err(|errors| {
        LoadError::Check(
            errors.iter().map(|error| graph.diagnostic(error)).collect(),
        )
    })?;
    let mut sources = vec![(String::from("main"), graph.entry.text)];
    sources.extend(graph.files.into_iter().map(|file| (file.stem, file.text)));
    Ok(Script {
        program: fipe::compile::compile(&unit),
        sources,
    })
}

/// Load a script as [`load`] does, checked for the guarded runtime.
///
/// [`Executable::check_script`] checks it with the same `check_at`
/// semantics (the entry is `main`, its stem the home of `self.child`),
/// every file supplied from the graph, and every diagnostic is located
/// as [`load`] locates it.
///
/// # Errors
/// [`LoadError`] when a file cannot be read, the unit does not check,
/// or the producer refuses it.
///
/// # Panics
/// When a report without diagnostics has no executable, a Core defect.
pub fn load_checked(path: &Path) -> Result<CheckedScript, LoadError> {
    let graph = Graph::read(path)?;
    let files = graph
        .files
        .iter()
        .map(|file| (file.stem.clone(), file.text.clone()))
        .collect();
    let report = Executable::check_script(
        &graph.entry.text,
        &graph.home,
        files,
        &crate::declarations(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .map_err(LoadError::Prepare)?;
    if !report.diagnostics().is_empty() {
        return Err(LoadError::Check(
            report
                .diagnostics()
                .iter()
                .map(|error| graph.diagnostic(error))
                .collect(),
        ));
    }
    let executable = report
        .into_executable()
        .expect("a report without diagnostics carries its executable");
    // The legacy run locates a refusal at the main body's node, the
    // last line; with no line it falls back to the module's start.
    let last = graph
        .main
        .entries
        .iter()
        .rev()
        .find_map(|entry| match entry {
            Entry::Line(line) => graph.main.expr(*line).map(|expr| expr.span),
            Entry::Item(_) => None,
        });
    let last_line = Source::new(&graph.entry.text)
        .line_col(last.map_or(0, |span| span.start));
    let mut sources = vec![(String::from("main"), graph.entry.text)];
    sources.extend(graph.files.into_iter().map(|file| (file.stem, file.text)));
    Ok(CheckedScript {
        executable,
        sources,
        last_line,
        path: graph.entry.path,
    })
}

impl File {
    /// Canonical file identity (the entry uses its original filename stem).
    #[must_use]
    pub fn stem(&self) -> &str {
        &self.stem
    }
    /// Original path used to read this file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Original source bytes, kept coherent with the graph's parsed module.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Immutable original source graph, shared by execution and documentation tools.
#[derive(Clone, Debug)]
pub struct Graph {
    entry: File,
    main: Module,
    directory: PathBuf,
    home: String,
    files: Vec<File>,
    modules: Vec<(String, Module)>,
}

impl Graph {
    /// Read and parse the entry and reachable imports using ordinary load rules.
    ///
    /// # Errors
    /// An unreadable file or syntax diagnostics in the original graph.
    pub fn read(path: &Path) -> Result<Self, LoadError> {
        let text = read(path)?;
        let main = parsed(path, &text)?;
        let home = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut graph = Self {
            entry: File {
                stem: home.clone(),
                path: path.to_path_buf(),
                text,
            },
            main,
            directory: path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf(),
            home,
            files: Vec::new(),
            modules: Vec::new(),
        };
        graph.discover(
            graph.home.clone(),
            path.to_path_buf(),
            uses(&graph.main).collect(),
        )?;
        Ok(graph)
    }

    /// The entry's original source and parsed module.
    #[must_use]
    pub const fn entry(&self) -> (&File, &Module) {
        (&self.entry, &self.main)
    }
    /// Reachable canonical files in deterministic loader order.
    pub fn files(&self) -> impl Iterator<Item = (&File, &Module)> {
        self.files
            .iter()
            .zip(self.modules.iter().map(|(_, module)| module))
    }
    /// Coherent supplied modules for Core checking.
    #[must_use]
    pub fn modules(&self) -> &[(String, Module)] {
        &self.modules
    }
    /// Find the original source for a canonical file identity.
    #[must_use]
    pub fn file(&self, stem: &str) -> Option<&File> {
        self.files.iter().find(|file| file.stem == stem)
    }

    /// Independent overlay for a fragment, seeded by its owner's private scope.
    /// Original modules, exports and import edges remain unchanged.
    ///
    /// # Errors
    /// Owner resolution, source reads or syntax diagnostics.
    pub fn with_imports(
        &self,
        owner: Option<&str>,
        fragment: &Module,
    ) -> Result<Self, LoadError> {
        let (file, module) = match owner {
            None => self.entry(),
            Some(stem) => self
                .files()
                .find(|(file, _)| file.stem == stem)
                .ok_or_else(|| LoadError::Read {
                    path: self.entry.path.clone(),
                    error: io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("missing original graph owner {stem}"),
                    ),
                })?,
        };
        let (prior, errors) = fipe::resolve::resolve_partial_at(
            module,
            &crate::declarations(),
            &self.modules,
            Some(&file.stem),
        );
        if !errors.is_empty() {
            return Err(LoadError::Check(
                errors
                    .iter()
                    .map(|error| {
                        located(
                            &file.path,
                            &file.text,
                            error.span,
                            error.reason.to_string(),
                        )
                    })
                    .collect(),
            ));
        }
        let roots = fipe::resolve::imported_modules_after(fragment, &prior)
            .into_iter()
            .map(|(root, _)| root)
            .collect();
        let mut overlay = self.clone();
        overlay.discover(file.stem.clone(), file.path.clone(), roots)?;
        Ok(overlay)
    }

    fn discover(
        &mut self,
        owner: String,
        path: PathBuf,
        roots: Vec<String>,
    ) -> Result<(), LoadError> {
        let declarations = crate::declarations();
        let mut pending = vec![(owner, path, roots)];
        while let Some((owner, path, roots)) = pending.pop() {
            for root in roots {
                if !root.starts_with("self.")
                    && declarations.get_module(&root).is_some()
                {
                    continue;
                }
                let Some(stem) = fipe::resolve::module_key(Some(&owner), &root)
                else {
                    continue;
                };
                // An inherited alias can already name a child with a non-root path.
                if self.files.iter().any(|loaded| loaded.stem == stem) {
                    continue;
                }
                let file = root.strip_prefix("self.").map_or_else(
                    || self.directory.join(format!("{root}.fipe")),
                    |child| {
                        path.with_extension("").join(format!("{child}.fipe"))
                    },
                );
                if !file.exists() {
                    continue;
                }
                let text = read(&file)?;
                let module = parsed(&file, &text)?;
                pending.push((
                    stem.clone(),
                    file.clone(),
                    uses(&module).collect(),
                ));
                self.modules.push((stem.clone(), module));
                self.files.push(File {
                    stem,
                    path: file,
                    text,
                });
            }
        }
        Ok(())
    }

    /// Locate an ordinary Core diagnostic in this graph.
    #[must_use]
    pub fn diagnostic(&self, error: &check::Error) -> Diagnostic {
        diagnostic(error, &self.entry.path, &self.entry.text, &self.files)
    }
}

fn read(path: &Path) -> Result<String, LoadError> {
    fs::read_to_string(path).map_err(|error| LoadError::Read {
        path: path.to_path_buf(),
        error,
    })
}

/// A file parsed whole, or its syntax errors.
fn parsed(path: &Path, text: &str) -> Result<Module, LoadError> {
    parse(lex(text)).map_err(|errors| {
        LoadError::Check(
            errors
                .iter()
                .map(|error| {
                    located(path, text, error.span, error.reason.to_string())
                })
                .collect(),
        )
    })
}

/// The stems a module's `use` lines name.
fn uses(module: &Module) -> impl Iterator<Item = String> {
    fipe::resolve::imported_modules(module)
        .into_iter()
        .map(|(root, _)| root)
}

fn located(path: &Path, text: &str, span: Span, message: String) -> Diagnostic {
    let (line, column) = Source::new(text).line_col(span.start);
    Diagnostic {
        path: path.to_path_buf(),
        line,
        column,
        message,
    }
}

/// A checker diagnostic in the file it names: the script, or a file
/// module by its stem.
fn diagnostic(
    error: &check::Error,
    path: &Path,
    text: &str,
    files: &[File],
) -> Diagnostic {
    let in_file = |stem: &str, span: Span, message: String| {
        files.iter().find(|file| file.stem == stem).map_or_else(
            || located(path, text, span, message.clone()),
            |file| located(&file.path, &file.text, span, message.clone()),
        )
    };
    match error {
        check::Error::Syntax(error) => {
            located(path, text, error.span, error.reason.to_string())
        }
        check::Error::Resolve(error) => {
            located(path, text, error.span, error.reason.to_string())
        }
        check::Error::Type(error) => {
            located(path, text, error.span, error.reason.to_string())
        }
        check::Error::File { stem, error } => {
            in_file(stem, error.span, error.reason.to_string())
        }
        check::Error::FileResolve { stem, error } => {
            in_file(stem, error.span, error.reason.to_string())
        }
        check::Error::FileType { stem, error } => {
            in_file(stem, error.span, error.reason.to_string())
        }
        check::Error::Compile {
            origin,
            span,
            what,
            reason,
        } => {
            use fipe::resolve::Origin;
            let message = what.describe(reason);
            match origin {
                Origin::File(stem) => in_file(stem, *span, message),
                Origin::Prelude => located(
                    Path::new("prelude.fipe"),
                    fipe::decl::prelude_source(),
                    *span,
                    message,
                ),
                Origin::Commands | Origin::Host(_) => {
                    let name = match origin {
                        Origin::Host(name) => name.as_str(),
                        _ => "commands",
                    };
                    let source = crate::sources()
                        .iter()
                        .find(|(key, _)| *key == name)
                        .expect("loaded std declaration source")
                        .1;
                    located(
                        Path::new(&format!("{name}.fipe")),
                        source,
                        *span,
                        message,
                    )
                }
                Origin::This | Origin::Line(_) => {
                    located(path, text, *span, message)
                }
            }
        }
    }
}
