//! Checking scripts through a store by reconstructing cached code or storing the results of a fresh check.

use super::checked_session::CheckedReport;
use super::code::{script_report, Executable};
use super::Producer;
use crate::check;
use crate::meter::RunMeter;
use alloc::{rc::Rc, string::String, vec::Vec};

impl Executable {
    /// Check a script as [`Self::check_script`] does, reusing its entries
    /// in `store` from an earlier check with equal inputs on this build.
    ///
    /// A hit returns the report of the cold check that stored it, charged
    /// that check's totals: when they do not fit `limits`, or any entry is
    /// missing, stale, foreign or corrupt, the script is checked cold, so
    /// the result is always the cold one. A cold check stores the fresh
    /// producer's entry, and the context and script entries only when it
    /// has no diagnostic.
    ///
    /// Unlike [`super::check_cached`](super::super::check_cached),
    /// nothing a caller can read differs on a hit: the report's source,
    /// warnings, diagnostics and entries and the executable's source,
    /// charges and run are the cold ones. The stored entries omit
    /// documentation only inside the executable's code.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_script`].
    #[expect(
        clippy::too_many_arguments,
        reason = "the script inputs of check_script plus its store"
    )]
    pub fn check_script_cached(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        declarations: &crate::decl::Declarations,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
        store: &dyn super::Store,
    ) -> Result<CheckedReport, super::PrepareError> {
        let keys = super::cache::Keys::script(
            declarations,
            &files_text,
            source,
            home,
            options,
            declaration_limits,
        );
        if let Some(report) = Self::reused(&keys, store, source, limits) {
            return Ok(report);
        }
        Self::stored(
            &keys,
            store,
            (source, home, files_text),
            (declarations, None),
            options,
            declaration_limits,
            limits,
        )
    }

    /// Check a script as [`Self::check_prepared_script`] does over
    /// `library::prepare_bound(sources, roots, declarations, limits,
    /// bindings)`, reusing its entries in `store` as
    /// [`Self::check_script_cached`] does. The key covers every input,
    /// and a hit does not prepare.
    ///
    /// The sources are the caller's own, so only their count bounds the
    /// preparation (`modules` is `sources.len()`, `source_bytes`
    /// unbounded); `limits` charges their text as
    /// [`Self::check_prepared_script`] does.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_prepared_script`]. A library that does not
    /// prepare is refused as a raw stem that names a prepared source is,
    /// with `InvalidSource` at no site; `prepare_bound` names its error.
    #[expect(
        clippy::too_many_arguments,
        reason = "the inputs of prepare_bound and check_prepared_script plus \
                  the store"
    )]
    pub fn check_bound_script_cached(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        sources: &[crate::library::Source<'_>],
        roots: &[&str],
        bindings: &[crate::library::Binding<'_>],
        declarations: &crate::decl::Declarations,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
        store: &dyn super::Store,
    ) -> Result<CheckedReport, super::PrepareError> {
        let keys = super::cache::Keys::bound(
            declarations,
            (sources, roots, bindings),
            &files_text,
            source,
            home,
            options,
            declaration_limits,
        );
        if let Some(report) = Self::reused(&keys, store, source, limits) {
            return Ok(report);
        }
        let refused = super::PrepareError::InvalidSource {
            site: crate::token::Span::default(),
        };
        let library = crate::library::Limits {
            modules: sources.len(),
            source_bytes: usize::MAX,
        };
        let prepared = crate::library::prepare_bound(
            sources,
            roots,
            declarations,
            library,
            bindings,
        )
        .map_err(|_| refused.clone())?;
        let selected: alloc::collections::BTreeSet<_> =
            prepared.sources().map(|(name, _)| name).collect();
        if files_text
            .iter()
            .any(|(name, _)| selected.contains(name.as_str()))
        {
            return Err(refused);
        }
        Self::stored(
            &keys,
            store,
            (source, home, files_text),
            (prepared.declarations(), Some(&prepared)),
            options,
            declaration_limits,
            limits,
        )
    }

    /// Check a script as [`Self::check_prepared_script`] does, reusing its
    /// entries in `store` as [`Self::check_script_cached`] does. The key
    /// covers every source and binding of `prepared` and its declarations.
    /// The entries are those of [`Self::check_bound_script_cached`] for
    /// the same library.
    ///
    /// # Errors
    ///
    /// As for [`Self::check_prepared_script`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use fipe_admit::admit::{Executable, Store};
    /// # use fipe_library::library::{self, path, Limits};
    /// # use fipe_semantic::decl::Declarations;
    /// use std::{cell::RefCell, collections::BTreeMap};
    ///
    /// #[derive(Default)]
    /// struct Memory(RefCell<BTreeMap<String, Vec<u8>>>);
    /// impl Store for Memory {
    ///     fn get(&self, name: &str) -> Option<Vec<u8>> {
    ///         self.0.borrow().get(name).cloned()
    ///     }
    ///     fn put(&self, name: &str, bytes: &[u8]) {
    ///         self.0.borrow_mut().insert(name.into(), bytes.into());
    ///     }
    /// }
    ///
    /// let prepared = library::prepare_bound(
    ///     path::SOURCES, &["std"], &Declarations::new(),
    ///     Limits { modules: 2, source_bytes: 16_384 }, &[],
    /// ).unwrap();
    /// let store = Memory::default();
    /// // The second check reads what the first one put.
    /// for _ in 0..2 {
    ///     let report = Executable::check_prepared_script_cached(
    ///         "use std.path\npath.parse \"a/b\"", "main", vec![], &prepared,
    ///         Default::default(), Default::default(), Default::default(), &store,
    ///     ).unwrap();
    ///     assert!(report.into_executable().is_some());
    /// }
    /// assert_eq!(store.0.borrow().len(), 3);
    /// ```
    #[expect(
        clippy::too_many_arguments,
        reason = "the inputs of check_prepared_script plus its store"
    )]
    pub fn check_prepared_script_cached(
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        prepared: &crate::library::Prepared,
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
        store: &dyn super::Store,
    ) -> Result<CheckedReport, super::PrepareError> {
        super::code::refuse_selected(prepared, &files_text)?;
        let keys = super::cache::Keys::prepared(
            prepared,
            &files_text,
            source,
            home,
            options,
            declaration_limits,
        );
        if let Some(report) = Self::reused(&keys, store, source, limits) {
            return Ok(report);
        }
        Self::stored(
            &keys,
            store,
            (source, home, files_text),
            (prepared.declarations(), Some(prepared)),
            options,
            declaration_limits,
            limits,
        )
    }

    /// The report of the cold check `keys` names in `store`, when every
    /// entry is there and fits `limits`.
    fn reused(
        keys: &super::cache::Keys,
        store: &dyn super::Store,
        source: &str,
        limits: super::ProducerLimits,
    ) -> Option<CheckedReport> {
        let (executable, warnings) = keys
            .load(store)
            .and_then(|decoded| Self::cached(decoded, source, limits))
            .ok()?;
        Some(script_report(
            source,
            Vec::new(),
            warnings,
            Some(executable),
        ))
    }

    /// The cold check of a script on a fresh producer, its entries put
    /// under `keys`: the producer's always, the context and script ones
    /// when it has no diagnostic.
    fn stored(
        keys: &super::cache::Keys,
        store: &dyn super::Store,
        (source, home, files_text): (&str, &str, Vec<(String, String)>),
        input: (
            &crate::decl::Declarations,
            Option<&crate::library::Prepared>,
        ),
        options: check::Options,
        declaration_limits: super::Limits,
        limits: super::ProducerLimits,
    ) -> Result<CheckedReport, super::PrepareError> {
        let (owner, totals) =
            Producer::charged(input.0, None, declaration_limits, limits)?;
        // Before the script publishes into it.
        let producing = keys.put_producer(store, &owner, totals);
        let report = Self::script_owned(
            &owner,
            source,
            home,
            files_text,
            input,
            options,
            declaration_limits,
            limits,
        )?;
        if let Some(producing) = producing {
            Self::keep(keys, store, &producing, &report);
        }
        Ok(report)
    }

    /// Put the context and script entries of `report` over the producer
    /// entry `producing`, when it has no diagnostic.
    pub(super) fn keep(
        keys: &super::cache::Keys,
        store: &dyn super::Store,
        producing: &super::cache::Producing,
        report: &CheckedReport,
    ) {
        let Some(executable) = report
            .executable
            .as_ref()
            .filter(|_| report.diagnostics().is_empty())
        else {
            return;
        };
        let owner = &executable.0.owner;
        let side = super::cache::Side {
            totals: executable.0.charges,
            warnings: report.warnings().to_vec(),
            written: executable.1.as_deref().cloned(),
            ingress: executable.2,
            next_generation: owner.published.borrow().next_generation,
        };
        keys.put_script(store, producing, &executable.0, &side);
    }

    /// The executable a cold check published, from its decoded entries.
    pub(in super::super) fn cached(
        decoded: super::cache::Decoded,
        source: &str,
        limits: super::ProducerLimits,
    ) -> Result<(Self, Vec<crate::typed::Warning>), super::cache::Miss> {
        use super::cache::Miss;
        let super::cache::Decoded {
            producer,
            producer_totals,
            context,
            mut code,
            side,
        } = decoded;
        // A cold check charges `Producer::new` and the script on two fresh
        // meters; a misfit refuses there, so the hit is dropped.
        if !RunMeter::new(limits).fits(producer_totals)
            || !RunMeter::new(limits).fits(code.charges)
        {
            return Err(Miss::Misfit);
        }
        if !Rc::ptr_eq(&code.owner, &producer)
            || !Rc::ptr_eq(&code.catalog.checked_declarations, &context)
        {
            return Err(Miss::Shared);
        }
        drop(context);
        // The entry omits the catalog's source; the key holds it.
        Rc::get_mut(&mut code)
            .and_then(|code| Rc::get_mut(&mut code.catalog))
            .ok_or(Miss::Shared)?
            .source = source.into();
        if !producer.adopt_cached(&code.catalog, side.next_generation) {
            return Err(Miss::Catalog);
        }
        // Freshly decoded: no engine has reached these tables.
        let resources = code.program.tables.borrow().has_resources;
        Ok((
            Self(code, side.written.map(Rc::new), side.ingress, resources),
            side.warnings,
        ))
    }
}
