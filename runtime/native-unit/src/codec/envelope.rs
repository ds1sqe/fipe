//! The envelope format: the sources an executable built under a library
//! profile carries, their check, and the fingerprint that seals them.
use super::{
    bytes, distinct_sources, fnv, number, parsed, parsed_files, transported,
    CheckSources, Error, Reader, SourceProfile,
};
#[cfg(doc)]
use super::{embedded, Unit};
use fipe_admit::admit::{self, Executable, Limits, PrepareError, Store};
use fipe_base::error::nat;
use fipe_check::check::{self, Standalone};
use fipe_host_runner::PrepareProfile;
use fipe_library::library;
use fipe_semantic::decl::{self, Declarations};

/// The first eight bytes of an encoded [`Envelope`]. A [`Unit`] starts
/// with its fingerprint instead; one that equals these bytes fails to
/// decode as an envelope, so it is refused, never misread.
pub const ENVELOPE_MAGIC: [u8; 8] = *b"\0fipenv\x01";
const ENVELOPE_VERSION: u64 = 1;

/// The sources an executable built under a library profile carries.
///
/// They are the host declarations, the library sources with their
/// dependencies, roots and owner-local bindings, `main` and its file
/// modules, and a fingerprint that seals both the program they compile
/// to and every other byte of the envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub profile: SourceProfile,
    pub declarations: Vec<(String, String)>,
    /// Each library source: its name, text and declared dependencies.
    pub prepared: Vec<(String, String, Vec<String>)>,
    pub roots: Vec<String>,
    /// Each owner-local binding: owner, local name, target source.
    pub bindings: Vec<(String, String, String)>,
    pub main: String,
    pub files: Vec<(String, String)>,
    pub fingerprint: u64,
}

impl Envelope {
    /// The envelope of `main` and its file modules under `profile`'s
    /// declarations and prepared library, and its checked program.
    ///
    /// # Errors
    /// The Legacy profile, which carries a [`Unit`]; a source diagnostic
    /// or a located native transport refusal.
    pub fn new_checked(
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
    ) -> Result<(Self, Executable), String> {
        Self::new_in(profile, main, files, None, None)
    }

    /// As [`Self::new_checked`], its check reusing and filling `store`,
    /// as startup reuses an executable's [`embedded`] entries.
    ///
    /// # Errors
    /// As [`Self::new_checked`].
    pub fn new_cached(
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
        store: &dyn Store,
    ) -> Result<(Self, Executable), String> {
        Self::new_in(profile, main, files, None, Some(store))
    }

    pub(super) fn new_in(
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
        home: Option<&str>,
        store: Option<&dyn Store>,
    ) -> Result<(Self, Executable), String> {
        let prepared = profile.prepared().ok_or_else(|| {
            format!(
                "{}: the legacy profile builds a unit",
                nat::LEGACY_ENVELOPE.label()
            )
        })?;
        let owned = |text: &&str| String::from(*text);
        let mut envelope = Self {
            profile,
            declarations: profile
                .declaration_sources()
                .iter()
                .map(|(name, text)| (owned(name), owned(text)))
                .collect(),
            prepared: prepared
                .sources()
                .map(|(name, text)| {
                    let dependencies = prepared.dependencies(name);
                    let dependencies =
                        dependencies.into_iter().flatten().map(String::from);
                    (name.into(), text.into(), dependencies.collect())
                })
                .collect(),
            roots: vec![String::from("std")],
            bindings: prepared
                .bindings()
                .map(|row| {
                    (row.owner.into(), row.local.into(), row.target.into())
                })
                .collect(),
            main: main.into(),
            files,
            fingerprint: 0,
        };
        let (code, program) = envelope.checked(home, store)?;
        envelope.fingerprint = envelope.seal(program);
        Ok((envelope, code))
    }

    /// A program fingerprint sealed with every byte before the
    /// envelope's own fingerprint.
    pub(super) fn seal(&self, program: u64) -> u64 {
        let mut bytes = program.to_le_bytes().to_vec();
        bytes.extend(self.body());
        fnv(&bytes)
    }

    /// Prepare the library and check `main` over it, then verify native
    /// transport, all before any startup effect.
    ///
    /// # Errors
    /// Declarations or a library that do not prepare, a source
    /// diagnostic, or a located native transport refusal.
    pub fn compile_checked(&self) -> Result<Executable, String> {
        self.checked(None, None).map(|(code, _)| code)
    }

    /// The checked code, reusing `store`'s entries when there is one, so
    /// that a hit does not prepare the library, and the fingerprint of
    /// the join it emits.
    pub(super) fn checked(
        &self,
        home: Option<&str>,
        store: Option<&dyn Store>,
    ) -> Result<(Executable, u64), String> {
        let (files, options) = (self.files.clone(), check::Options::default());
        let (interface, limits) =
            (Limits::default(), admit::ProducerLimits::default());
        let report = match store {
            Some(store) => {
                let declarations = self.declarations()?;
                let dependencies = self.dependencies();
                let sources = self.library(&dependencies);
                let roots: Vec<&str> =
                    self.roots.iter().map(String::as_str).collect();
                let report = Executable::check_bound_script_cached(
                    &self.main,
                    home.unwrap_or_default(),
                    files,
                    &sources,
                    &roots,
                    &self.bindings(),
                    &declarations,
                    options,
                    interface,
                    limits,
                    store,
                );
                if matches!(report, Err(PrepareError::InvalidSource { .. })) {
                    // The library's own refusal, in the words of a check
                    // without a store.
                    self.prepared()?;
                }
                report
            }
            None => Executable::check_prepared_script(
                &self.main,
                home.unwrap_or_default(),
                files,
                &self.prepared()?,
                options,
                interface,
                limits,
            ),
        };
        let code = self.check_sources().executable(report)?;
        let fingerprint = transported(&code, || self.standalone_at(home))?;
        Ok((code, fingerprint))
    }

    /// The same sources checked by `Standalone` over the prepared
    /// library, as a VM runs them.
    ///
    /// # Errors
    /// As [`Self::compile_checked`], without the transport check.
    pub fn standalone(&self) -> Result<Standalone, String> {
        self.standalone_at(None)
    }

    pub(super) fn standalone_at(
        &self,
        home: Option<&str>,
    ) -> Result<Standalone, String> {
        let prepared = self.prepared()?;
        let module = parsed("main", &self.main)?;
        let files = parsed_files(&self.files)?;
        Standalone::check_prepared(
            &module,
            &prepared,
            &files,
            check::Options::default(),
            home,
        )
        .map_err(|errors| self.check_sources().diagnostics(&errors))
    }

    fn check_sources(&self) -> CheckSources<'_> {
        CheckSources {
            main: &self.main,
            host: &self.declarations,
            files: &self.files,
            prepared: &self.prepared,
        }
    }

    fn prepared(&self) -> Result<library::Prepared, String> {
        let declarations = self.declarations()?;
        let dependencies = self.dependencies();
        let sources = self.library(&dependencies);
        let roots: Vec<&str> = self.roots.iter().map(String::as_str).collect();
        // Its bytes are the executable's own, so only their count bounds
        // them, as `Executable::check_bound_script_cached` bounds them.
        let limits = library::Limits {
            modules: sources.len(),
            source_bytes: usize::MAX,
        };
        library::prepare_bound(
            &sources,
            &roots,
            &declarations,
            limits,
            &self.bindings(),
        )
        .map_err(|error| {
            let host: Vec<_> = self
                .declarations
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str()))
                .chain([("prelude", decl::prelude_source())])
                .collect();
            format!("the library: {}", error.diagnostic(&sources, &host))
        })
    }

    fn declarations(&self) -> Result<Declarations, String> {
        distinct_sources(&self.declarations, &self.files)
            .map_err(|error| error.diagnostic().to_string())?;
        self.check_sources().declarations()
    }

    fn dependencies(&self) -> Vec<Vec<&str>> {
        self.prepared
            .iter()
            .map(|(_, _, names)| names.iter().map(String::as_str).collect())
            .collect()
    }

    /// The library's sources, each with its entry of `dependencies`.
    fn library<'a>(
        &'a self,
        dependencies: &'a [Vec<&'a str>],
    ) -> Vec<library::Source<'a>> {
        self.prepared
            .iter()
            .zip(dependencies)
            .map(|((name, text, _), dependencies)| library::Source {
                name,
                text,
                dependencies,
            })
            .collect()
    }

    fn bindings(&self) -> Vec<library::Binding<'_>> {
        self.bindings
            .iter()
            .map(|(owner, local, target)| library::Binding {
                owner,
                local,
                target,
            })
            .collect()
    }

    /// The source of each namespace a Fault may name: the entry first,
    /// whatever its row is named, then its file modules, then the
    /// library's.
    #[must_use]
    pub fn sources(&self) -> Vec<(String, String)> {
        let main = (String::from("main"), self.main.clone());
        let library = self
            .prepared
            .iter()
            .map(|(name, text, _)| (name.clone(), text.clone()));
        std::iter::once(main)
            .chain(self.files.iter().cloned())
            .chain(library)
            .collect()
    }

    fn body(&self) -> Vec<u8> {
        let mut out = ENVELOPE_MAGIC.to_vec();
        number(&mut out, ENVELOPE_VERSION);
        number(
            &mut out,
            match self.profile {
                SourceProfile::Legacy => 0,
                SourceProfile::Standard => 1,
                SourceProfile::None => 2,
            },
        );
        let list = |out: &mut Vec<u8>, count: usize| number(out, count as u64);
        let text =
            |out: &mut Vec<u8>, text: &String| bytes(out, text.as_bytes());
        list(&mut out, self.declarations.len());
        for (name, source) in &self.declarations {
            text(&mut out, name);
            text(&mut out, source);
        }
        list(&mut out, self.prepared.len());
        for (name, source, dependencies) in &self.prepared {
            text(&mut out, name);
            text(&mut out, source);
            list(&mut out, dependencies.len());
            for name in dependencies {
                text(&mut out, name);
            }
        }
        list(&mut out, self.roots.len());
        for root in &self.roots {
            text(&mut out, root);
        }
        list(&mut out, self.bindings.len());
        for (owner, local, target) in &self.bindings {
            text(&mut out, owner);
            text(&mut out, local);
            text(&mut out, target);
        }
        text(&mut out, &self.main);
        list(&mut out, self.files.len());
        for (stem, source) in &self.files {
            text(&mut out, stem);
            text(&mut out, source);
        }
        out
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.body();
        number(&mut out, self.fingerprint);
        out
    }

    /// # Errors
    ///
    /// Bytes that are not an envelope: another magic or version, a
    /// Legacy or unknown profile, a list longer than the bytes left, a
    /// repeated name, or bytes after the fingerprint. Name checks
    /// follow the end check, in host, file and prepared source order.
    ///
    /// ```
    /// use fipe_native::codec::{Envelope, Error, SourceProfile};
    /// let (mut envelope, _) =
    ///     Envelope::new_checked(SourceProfile::None, "1", vec![]).unwrap();
    /// envelope.files = vec![("math".into(), "pub n = 2".into()); 2];
    /// assert_eq!(Envelope::decode(&envelope.encode()),
    ///     Err(Error::RepeatedFile("math".into())));
    /// ```
    pub fn decode(input: &[u8]) -> Result<Self, Error> {
        let rest = input
            .strip_prefix(&ENVELOPE_MAGIC)
            .ok_or(Error::Malformed)?;
        let mut input = Reader(rest);
        if input.number()? != ENVELOPE_VERSION {
            return Err(Error::Malformed);
        }
        let profile = match input.number()? {
            1 => SourceProfile::Standard,
            2 => SourceProfile::None,
            _ => return Err(Error::Malformed),
        };
        let pair = |input: &mut Reader<'_>| Ok((input.text()?, input.text()?));
        let declarations = input.list(16, pair)?;
        let prepared = input.list(24, |input| {
            Ok((input.text()?, input.text()?, input.list(8, Reader::text)?))
        })?;
        let roots = input.list(8, Reader::text)?;
        let bindings = input.list(24, |input| {
            Ok((input.text()?, input.text()?, input.text()?))
        })?;
        let main = input.text()?;
        let files = input.list(16, pair)?;
        let fingerprint = input.number()?;
        if !input.0.is_empty() {
            return Err(Error::Malformed);
        }
        distinct_sources(&declarations, &files)?;
        distinct(prepared.iter().map(|row| &row.0), Error::RepeatedPrepared)?;
        Ok(Self {
            profile,
            declarations,
            prepared,
            roots,
            bindings,
            main,
            files,
            fingerprint,
        })
    }
}

/// Keep the first repeated name and the list in which it occurred.
pub(super) fn distinct<'a>(
    names: impl Iterator<Item = &'a String>,
    repeated: fn(String) -> Error,
) -> Result<(), Error> {
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        if !seen.insert(name) {
            return Err(repeated(name.clone()));
        }
    }
    Ok(())
}
