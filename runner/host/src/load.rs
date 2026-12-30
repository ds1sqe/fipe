//! A script and the file modules it `use`s, read, checked against the
//! std host's declarations and compiled.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{source::profile_name, PrepareProfile};
use fipe_admit::admit::{
    Executable, Limits, PrepareError, ProducerLimits, Store,
};
use fipe_ast::ast::{Entry, Module};
use fipe_base::{
    error::{self, hst, Kind},
    token::{Source, Span},
};
use fipe_check::check::{self, Standalone};
use fipe_host::{declarations, display_path, SourceProfile};
use fipe_lex::lex::lex;
use fipe_parse::parse::parse;
use fipe_semantic::{decl, resolve};
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

/// A checked, compiled script.
#[derive(Debug)]
pub struct Script {
    pub program: Standalone,
    /// The source of each namespace a Fault may name: the entry first,
    /// whatever its row is named, then each file module by its stem. A
    /// file module may be named `main`.
    pub sources: Vec<(String, String)>,
}

/// A script checked for the guarded runtime: its [`Executable`], as
/// [`Executable::check_script`] produces it, run by
/// [`HostRun::run`](crate::HostRun::run).
pub struct CheckedScript {
    pub(crate) executable: Executable,
    /// The source of each namespace a Fault may name, as [`Script::sources`].
    pub sources: Vec<(String, String)>,
    /// The entry's last line, used for input and output refusals as on
    /// the trusted path.
    pub(crate) last_line: (usize, usize),
    /// The entry's path as it was read, used as run context in a gate refusal.
    pub(crate) path: PathBuf,
    /// The profile it was checked against, which picks its handler table.
    pub(crate) profile: SourceProfile,
}

/// A diagnostic located in the file it is about. Display uses
/// [`display_path`] without changing the path or message.
///
/// ```
/// use fipe_host_runner::Diagnostic;
/// use fipe_base::error::res;
/// let diagnostic = Diagnostic {
///     path: "count.fipe".into(), line: 1, column: 3,
///     entry: &res::UNKNOWN_NAME,
///     message: format!("{}: unknown name", res::UNKNOWN_NAME.label()),
/// };
/// assert_eq!(diagnostic.entry.id, "RES003");
/// assert_eq!(diagnostic.to_string(), format!("count.fipe:1:3: {}", diagnostic.message));
/// let second = Diagnostic {
///     path: "count\nrows.fipe".into(),
///     message: "one\ttwo".into(),
///     ..diagnostic
/// };
/// assert_eq!(second.to_string(), "count\\nrows.fipe:1:3: one\\ttwo");
/// assert_eq!(second.message, "one\ttwo");
/// assert_eq!(second.path.to_str(), Some("count\nrows.fipe"));
/// // A backslash that is part of a name is doubled.
/// if !std::path::is_separator('\\') {
///     let literal = Diagnostic { path: r"count\nrows.fipe".into(), ..second };
///     assert_eq!(literal.to_string(), r"count\\nrows.fipe:1:3: one\ttwo");
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    /// The reason chosen by the loader or checker.
    pub entry: &'static error::Entry,
    /// The label and detail without the file position.
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            display_path(&self.path),
            self.line,
            self.column,
            decl::visible(&self.message)
        )
    }
}

/// Why a script cannot run. Paths are shown with [`display_path`].
///
/// ```
/// use fipe_host_runner::LoadError;
/// let error = LoadError::MissingOwner { path: "entry.fipe".into(), stem: "book".into() };
/// assert_eq!(error.to_string(),
///     "entry.fipe: error[HST002] host.missing-owner: missing original graph owner book");
/// // A backslash that is part of a name is doubled.
/// if !std::path::is_separator('\\') {
///     let read = LoadError::Read {
///         path: r"entry\n.fipe".into(), error: std::io::Error::other("busy"),
///     };
///     assert_eq!(read.to_string(), r"entry\\n.fipe: error[HST001] host.read: cannot read: busy");
/// }
/// ```
#[derive(Debug)]
pub enum LoadError {
    /// A file that cannot be read.
    Read { path: PathBuf, error: io::Error },
    /// A fragment names an owner missing from the original graph.
    MissingOwner { path: PathBuf, stem: String },
    /// The script or a module it uses does not check.
    Check(Vec<Diagnostic>),
    /// The producer refused a checked load with
    /// invalid host declarations or an exceeded producer limit.
    Prepare(PrepareError),
}

impl LoadError {
    /// The first reason in load order. An empty list has no reason.
    ///
    /// ```
    /// use fipe_host_runner::LoadError;
    /// let error = LoadError::Read { path: "entry.fipe".into(), error: std::io::Error::other("busy") };
    /// assert_eq!(error.entry().unwrap().id, "HST001");
    /// assert_eq!(LoadError::Check(vec![]).entry(), None);
    /// ```
    #[must_use]
    pub const fn entry(&self) -> Option<&'static error::Entry> {
        match self {
            Self::Read { .. } => Some(&hst::READ),
            Self::MissingOwner { .. } => Some(&hst::MISSING_OWNER),
            Self::Check(diagnostics) => match diagnostics.as_slice().first() {
                Some(diagnostic) => Some(diagnostic.entry),
                None => None,
            },
            Self::Prepare(error) => Some(error.entry()),
        }
    }

    /// The kind of the first reason, if present.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_host_runner::LoadError;
    /// let error = LoadError::MissingOwner { path: "entry.fipe".into(), stem: "book".into() };
    /// assert_eq!(error.kind(), Some(Kind::Name));
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Option<Kind> {
        match self.entry() {
            Some(entry) => Some(entry.kind),
            None => None,
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, error } => {
                write!(
                    f,
                    "{}: {}: cannot read: {}",
                    display_path(path),
                    hst::READ.label(),
                    decl::visible(&error.to_string())
                )
            }
            Self::MissingOwner { path, stem } => {
                write!(
                    f,
                    "{}: {}: missing original graph owner {}",
                    display_path(path),
                    hst::MISSING_OWNER.label(),
                    decl::visible(stem)
                )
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
                write!(
                    f,
                    "the script cannot be prepared: {}",
                    error.diagnostic()
                )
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
    let program = Standalone::check(
        &graph.main,
        &declarations(),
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
    Ok(Script { program, sources })
}

/// Load a script as [`load`] does, checked for the guarded runtime
/// against the Legacy profile, as [`load_checked_in`] does.
///
/// # Errors
/// As for [`load_checked_in`].
pub fn load_checked(path: &Path) -> Result<CheckedScript, LoadError> {
    load_checked_in(path, SourceProfile::Legacy)
}

/// Load a script as [`load`] does, checked for the guarded runtime
/// against `profile`.
///
/// Legacy checks with [`Executable::check_script`] over the std host's
/// declarations; a profile with a library checks with
/// [`Executable::check_prepared_script`] over its prepared `std`, whose
/// sources then join [`CheckedScript::sources`]. An adjacent `std.fipe`
/// that a script imports is refused there, located at the import.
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
pub fn load_checked_in(
    path: &Path,
    profile: SourceProfile,
) -> Result<CheckedScript, LoadError> {
    checked(path, profile, None)
}

/// Load a script as [`load_checked_in`] does, reusing its check from
/// `store`.
///
/// [`Executable::check_script_cached`], and
/// [`Executable::check_prepared_script_cached`] for a profile with a
/// library, give the cold result either way.
///
/// # Errors
/// As for [`load_checked_in`].
///
/// # Panics
/// As for [`load_checked_in`].
pub fn load_checked_cached(
    path: &Path,
    profile: SourceProfile,
    store: &dyn Store,
) -> Result<CheckedScript, LoadError> {
    checked(path, profile, Some(store))
}

fn checked(
    path: &Path,
    profile: SourceProfile,
    store: Option<&dyn Store>,
) -> Result<CheckedScript, LoadError> {
    let graph = Graph::read_in(path, profile)?;
    let files = graph
        .files
        .iter()
        .map(|file| (file.stem.clone(), file.text.clone()))
        .collect();
    let prepared = profile.prepared();
    let report = match (&prepared, store) {
        (None, None) => Executable::check_script(
            &graph.entry.text,
            &graph.home,
            files,
            &declarations(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        ),
        (None, Some(store)) => Executable::check_script_cached(
            &graph.entry.text,
            &graph.home,
            files,
            &declarations(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
            store,
        ),
        (Some(prepared), Some(store)) => {
            Executable::check_prepared_script_cached(
                &graph.entry.text,
                &graph.home,
                files,
                prepared,
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
                store,
            )
        }
        (Some(prepared), None) => Executable::check_prepared_script(
            &graph.entry.text,
            &graph.home,
            files,
            prepared,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        ),
    }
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
    sources.extend(prepared.iter().flat_map(|prepared| {
        prepared
            .sources()
            .map(|(name, text)| (String::from(name), String::from(text)))
    }));
    Ok(CheckedScript {
        executable,
        sources,
        last_line,
        path: graph.entry.path,
        profile,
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

    /// Locate each resolution error in this file's original text.
    ///
    /// ```
    /// use fipe_host_runner::Graph;
    /// use fipe_semantic::resolve;
    /// let dir = std::env::temp_dir().join(format!("names-{}", std::process::id()));
    /// std::fs::create_dir(&dir).unwrap();
    /// let path = dir.join("names.fipe");
    /// std::fs::write(&path, "\nmissing\n").unwrap();
    /// let graph = Graph::read(&path).unwrap();
    /// let (file, module) = graph.entry();
    /// let (_, errors) = resolve::resolve_partial_at(
    ///     module, &fipe_host::declarations(), graph.modules(), Some(file.stem()),
    /// );
    /// let error = file.resolution_errors(&errors);
    /// assert!(error.to_string().contains(":2:1: error[RES003]"));
    /// std::fs::remove_dir_all(dir).unwrap();
    /// ```
    #[must_use]
    pub fn resolution_errors(&self, errors: &[resolve::Error]) -> LoadError {
        LoadError::Check(
            errors
                .iter()
                .map(|error| {
                    located(
                        &self.path,
                        &self.text,
                        error.span,
                        error.reason.entry(),
                        &error.reason,
                    )
                })
                .collect(),
        )
    }
}

type ImportRoots = Vec<(String, Span)>;

/// Immutable original source graph, shared by execution and documentation tools.
#[derive(Clone, Debug)]
pub struct Graph {
    entry: File,
    main: Module,
    directory: PathBuf,
    home: String,
    files: Vec<File>,
    modules: Vec<(String, Module)>,
    profile: SourceProfile,
}

impl Graph {
    /// Read and parse the entry and reachable imports using ordinary load
    /// rules, under the Legacy profile.
    ///
    /// # Errors
    /// An unreadable file or syntax diagnostics in the original graph.
    pub fn read(path: &Path) -> Result<Self, LoadError> {
        Self::read_in(path, SourceProfile::Legacy)
    }

    /// Read as [`Self::read`] does under `profile`: its host modules and
    /// prepared `std` are not read from disk, and an adjacent `std.fipe`
    /// that a file imports is refused at that import.
    ///
    /// # Errors
    /// An unreadable file, syntax diagnostics in the original graph, or
    /// an adjacent file that a prepared root would shadow.
    pub fn read_in(
        path: &Path,
        profile: SourceProfile,
    ) -> Result<Self, LoadError> {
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
            profile,
        };
        graph.discover(
            graph.home.clone(),
            path.to_path_buf(),
            resolve::imported_modules(&graph.main),
        )?;
        Ok(graph)
    }

    /// The profile the graph was read under.
    #[must_use]
    pub const fn profile(&self) -> SourceProfile {
        self.profile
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
    /// A refusal at an import in the fragment uses its span as an offset
    /// in the owner. For code extracted from documentation, translate
    /// those spans with [`Self::with_mapped_imports`].
    ///
    /// ```
    /// use fipe_host_runner::Graph;
    /// use fipe_lex::lex::lex;
    /// use fipe_parse::parse::parse;
    /// let dir = std::env::temp_dir().join(format!("owner-{}", std::process::id()));
    /// std::fs::create_dir(&dir).unwrap();
    /// let file = dir.join("owner.fipe");
    /// std::fs::write(&file, "n = 1\n").unwrap();
    /// let graph = Graph::read(&file).unwrap();
    /// let fragment = parse(lex("n == 1")).unwrap();
    /// let overlay = graph.with_imports(None, &fragment).unwrap();
    /// assert_eq!(overlay.entry().0.text(), "n = 1\n");
    /// std::fs::remove_dir_all(dir).unwrap();
    /// ```
    ///
    /// # Errors
    /// Owner resolution, source reads or syntax diagnostics.
    pub fn with_imports(
        &self,
        owner: Option<&str>,
        fragment: &Module,
    ) -> Result<Self, LoadError> {
        let (file, roots) = self.fragment_imports(owner, fragment)?;
        self.overlay(file, roots)
    }

    /// As [`Self::with_imports`], translating only the fragment's import
    /// spans from fragment bytes to original owner bytes. The owner's
    /// own errors and imports found in other files use their own sources.
    ///
    /// Returns `Ok(None)` if any import has no mapping or the mapped
    /// span is not a valid slice of the owner's UTF-8 text. No fragment
    /// imports are read in that case.
    ///
    /// ```
    /// use fipe_base::token::Span;
    /// use fipe_host::SourceProfile;
    /// use fipe_host_runner::Graph;
    /// use fipe_lex::lex::lex;
    /// use fipe_parse::parse::parse;
    /// let dir = std::env::temp_dir().join(format!("example-{}", std::process::id()));
    /// std::fs::create_dir(&dir).unwrap();
    /// let path = dir.join("owner.fipe");
    /// let prefix = "# Example\n# ";
    /// std::fs::write(&path, format!("{prefix}use std.path\n42\n")).unwrap();
    /// std::fs::write(dir.join("std.fipe"), "").unwrap();
    /// let graph = Graph::read_in(&path, SourceProfile::Standard).unwrap();
    /// let fragment = parse(lex("use std.path\nTrue")).unwrap();
    /// let error = graph.with_mapped_imports(None, &fragment, &|span| Some(Span {
    ///     start: prefix.len() + span.start,
    ///     end: prefix.len() + span.end,
    /// })).unwrap_err();
    /// assert!(error.to_string().contains("owner.fipe:2:7: error[HST003]"));
    /// std::fs::remove_dir_all(dir).unwrap();
    /// ```
    ///
    /// # Errors
    /// Owner resolution, source reads or import diagnostics.
    pub fn with_mapped_imports(
        &self,
        owner: Option<&str>,
        fragment: &Module,
        map: &dyn Fn(Span) -> Option<Span>,
    ) -> Result<Option<Self>, LoadError> {
        let (file, mut roots) = self.fragment_imports(owner, fragment)?;
        for (_, span) in &mut roots {
            let Some(mapped) = map(*span) else {
                return Ok(None);
            };
            if file.text.get(mapped.start..mapped.end).is_none() {
                return Ok(None);
            }
            *span = mapped;
        }
        self.overlay(file, roots).map(Some)
    }

    fn fragment_imports(
        &self,
        owner: Option<&str>,
        fragment: &Module,
    ) -> Result<(&File, ImportRoots), LoadError> {
        let (file, module) = match owner {
            None => self.entry(),
            Some(stem) => self
                .files()
                .find(|(file, _)| file.stem == stem)
                .ok_or_else(|| LoadError::MissingOwner {
                    path: self.entry.path.clone(),
                    stem: stem.to_owned(),
                })?,
        };
        // The owner's imports of the profile's library resolve too.
        let mut modules = self.profile.library_modules();
        modules.extend_from_slice(&self.modules);
        let (prior, errors) = resolve::resolve_partial_at(
            module,
            &self.profile.declarations(),
            &modules,
            Some(&file.stem),
        );
        if !errors.is_empty() {
            return Err(file.resolution_errors(&errors));
        }
        Ok((file, resolve::imported_modules_after(fragment, &prior)))
    }

    fn overlay(
        &self,
        file: &File,
        roots: ImportRoots,
    ) -> Result<Self, LoadError> {
        let mut overlay = self.clone();
        overlay.discover(file.stem.clone(), file.path.clone(), roots)?;
        Ok(overlay)
    }

    fn discover(
        &mut self,
        owner: String,
        path: PathBuf,
        roots: ImportRoots,
    ) -> Result<(), LoadError> {
        let declarations = self.profile.declarations();
        let prepared = self.profile.prepared();
        let mut pending = vec![(owner, path, roots)];
        while let Some((owner, path, roots)) = pending.pop() {
            for (root, span) in roots {
                if !root.starts_with("self.")
                    && declarations.get_module(&root).is_some()
                {
                    continue;
                }
                // For a prepared import root, refuse an existing
                // adjacent path without reading it.
                if prepared
                    .as_ref()
                    .is_some_and(|p| p.sources().any(|(name, _)| name == root))
                {
                    let shadow = self.directory.join(format!("{root}.fipe"));
                    if shadow.exists() {
                        return Err(self.shadowed(&path, span, &root));
                    }
                    continue;
                }
                let Some(stem) = resolve::module_key(Some(&owner), &root)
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
                    resolve::imported_modules(&module),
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

    /// The refusal of an import of `root` at `span` in the file read
    /// from `owner` while an adjacent `root.fipe` exists.
    fn shadowed(&self, owner: &Path, span: Span, root: &str) -> LoadError {
        let text = std::iter::once(&self.entry)
            .chain(&self.files)
            .find(|file| file.path == owner)
            .map_or("", |file| file.text.as_str());
        LoadError::Check(vec![located(
            owner,
            text,
            span,
            &hst::SHADOWED,
            &format_args!(
                "the {} profile supplies `{root}`; the adjacent {root}.fipe \
                 would shadow it, so rename it",
                profile_name(self.profile)
            ),
        )])
    }

    /// Locate an ordinary Core diagnostic in this graph.
    #[must_use]
    pub fn diagnostic(&self, error: &check::Error) -> Diagnostic {
        diagnostic(
            error,
            &self.entry.path,
            &self.entry.text,
            &self.files,
            self.profile,
        )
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
                    located(
                        path,
                        text,
                        error.span,
                        error.reason.entry(),
                        &error.reason,
                    )
                })
                .collect(),
        )
    })
}

fn located(
    path: &Path,
    text: &str,
    span: Span,
    entry: &'static error::Entry,
    detail: &dyn fmt::Display,
) -> Diagnostic {
    let message = format!("{}: {detail}", entry.label());
    located_message(path, text, span, entry, message)
}

fn located_message(
    path: &Path,
    text: &str,
    span: Span,
    entry: &'static error::Entry,
    message: String,
) -> Diagnostic {
    let (line, column) = Source::new(text).line_col(span.start);
    Diagnostic {
        path: path.to_path_buf(),
        line,
        column,
        entry,
        message,
    }
}

/// A checker diagnostic in the file it names: the script, a file
/// module by its stem, or a prepared library source by its name.
fn diagnostic(
    error: &check::Error,
    path: &Path,
    text: &str,
    files: &[File],
    profile: SourceProfile,
) -> Diagnostic {
    use resolve::Origin;

    let (origin, span, message) = error.diagnostic();
    let located = |path: &Path, text: &str, message| {
        located_message(path, text, span, error.entry(), message)
    };
    let host = |name: &str, message| {
        // As for a Fault in an unknown namespace, use offset zero
        // when the host has no source for this name.
        let source = profile
            .declaration_sources()
            .iter()
            .find(|(key, _)| *key == name)
            .map_or("", |(_, source)| source);
        located(Path::new(&format!("{name}.fipe")), source, message)
    };
    let stem = match &origin {
        Origin::This | Origin::Line(_) => {
            return located(path, text, message);
        }
        Origin::File(stem) => stem,
        Origin::Prelude => {
            return located(
                Path::new("prelude.fipe"),
                decl::prelude_source(),
                message,
            );
        }
        Origin::Commands => return host("commands", message),
        Origin::Host(name) => return host(name, message),
    };
    if let Some(file) = files.iter().find(|file| file.stem == *stem) {
        return located(&file.path, &file.text, message);
    }
    if let Some(prepared) = profile.prepared() {
        if let Some((name, source)) =
            prepared.sources().find(|(name, _)| *name == stem)
        {
            return located(
                Path::new(&format!("{name}.fipe")),
                source,
                message,
            );
        }
    }
    located(path, text, message)
}
