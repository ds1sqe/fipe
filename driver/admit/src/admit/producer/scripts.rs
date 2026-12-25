//! One checked Prelude and one set of checked host declarations for many
//! scripts, each script published by its own producer.

use super::cache::{debug_digest, Digest, Keys, Opened, Producing};
use super::{CheckedReport, PrepareError, Producer, Store};
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::{Charges, RunMeter};
use crate::{check, decl::Declarations, library::Prepared};
use alloc::{
    boxed::Box, collections::BTreeMap, rc::Rc, string::String, vec::Vec,
};
use core::cell::{OnceCell, RefCell};

/// The host declarations of scripts with no files of their own, checked
/// by the first script that needs them, what that check charged, and the
/// Prelude types compared with them since.
#[derive(Default)]
pub struct SharedDeclarations(OnceCell<Kept>);
struct Kept {
    checked: Rc<CheckedDeclarations>,
    charges: Charges,
    /// The label of each Prelude type that compared as compatible, with
    /// what that comparison charged.
    compared: RefCell<BTreeMap<String, Charges>>,
}
impl SharedDeclarations {
    /// The kept declarations, charging `meter` what checking them charged
    /// the script that did. `None` when none are kept or the charge does
    /// not fit: that script checks them itself and so is refused where a
    /// script checked alone is.
    pub(super) fn replay(
        &self,
        meter: &RunMeter,
    ) -> Option<Rc<CheckedDeclarations>> {
        let kept = self.0.get()?;
        replayed(meter, kept.charges).then(|| Rc::clone(&kept.checked))
    }
    /// Keep declarations a script checked, with the charges it paid
    /// between `before` and `after`.
    pub(super) fn keep(
        &self,
        checked: &Rc<CheckedDeclarations>,
        before: Charges,
        after: Charges,
    ) {
        let _ = self.0.set(Kept {
            checked: Rc::clone(checked),
            charges: between(before, after),
            compared: RefCell::default(),
        });
    }
    /// Make the comparison of the Prelude type `label` against `checked`,
    /// or charge `meter` what it charged the script that made it. The
    /// comparison is made when none is kept, when its charge does not fit
    /// (so it names the bound it names alone) and when `checked` is not
    /// the kept check. Only a comparison that passes is kept.
    pub(super) fn compare<E>(
        &self,
        checked: &Rc<CheckedDeclarations>,
        label: &str,
        meter: &RunMeter,
        compare: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        let Some(kept) = self
            .0
            .get()
            .filter(|kept| Rc::ptr_eq(&kept.checked, checked))
        else {
            return compare();
        };
        if kept
            .compared
            .borrow()
            .get(label)
            .is_some_and(|charges| replayed(meter, *charges))
        {
            return Ok(());
        }
        let before = meter.charges();
        compare()?;
        kept.compared
            .borrow_mut()
            .insert(String::from(label), between(before, meter.charges()));
        Ok(())
    }
}
/// Charge `meter` the kept `charges` if they fit; a charge that does not
/// fit leaves the meter as it was.
pub(super) fn replayed(meter: &RunMeter, charges: Charges) -> bool {
    meter.fits(charges) && meter.reserve(charges).is_ok()
}
/// What was charged between two readings of one meter.
pub(super) const fn between(before: Charges, after: Charges) -> Charges {
    Charges {
        nodes: after.nodes - before.nodes,
        edges: after.edges - before.edges,
        members: after.members - before.members,
        work: after.work - before.work,
    }
}

/// What the host declares: its own declarations, or a prepared library
/// with its owner-local imports.
enum Host {
    Declarations(Box<Declarations>),
    Prepared(Prepared),
}
impl Host {
    fn input(&self) -> (&Declarations, Option<&Prepared>) {
        match self {
            Self::Declarations(declarations) => (declarations, None),
            Self::Prepared(prepared) => {
                (prepared.declarations(), Some(prepared))
            }
        }
    }
}

/// The Prelude checked on its own.
struct Prelude {
    intrinsics: Rc<CheckedDeclarations>,
    /// The empty declarations the Prelude was checked from, copied into
    /// each producer in place of parsing the Prelude text again.
    canonical: Declarations,
    charges: Charges,
}
impl Prelude {
    fn producer(&self) -> Rc<Producer> {
        Producer::around(Rc::clone(&self.intrinsics), self.canonical.clone())
    }
}

/// The store of a `Scripts`, with what its scripts share of the entries.
struct Stored {
    store: Rc<dyn Store>,
    /// The digest of the host declarations, which every key takes.
    digest: Digest,
    /// The producer entry the store had when the value was made.
    opened: Option<Opened>,
    /// The producer entry put for the first script checked here.
    producing: OnceCell<Option<Producing>>,
}
impl Stored {
    fn open(
        store: Rc<dyn Store>,
        declarations: &Declarations,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
    ) -> Self {
        let digest = debug_digest(declarations);
        let options = check::Options::default();
        // The key of the producer entry takes nothing of a script.
        let keys = Keys::digested(
            &digest,
            None,
            &[],
            "",
            "",
            options,
            declaration_limits,
        );
        let opened = keys
            .open_producer(&*store)
            .ok()
            .filter(|opened| RunMeter::new(limits).fits(opened.totals));
        Self {
            store,
            digest,
            opened,
            producing: OnceCell::new(),
        }
    }

    /// The report of the check `keys` names, when its entries are there
    /// and fit. The code is published by a producer of its own.
    fn read(
        &self,
        keys: &Keys,
        source: &str,
        limits: super::super::ProducerLimits,
    ) -> Option<CheckedReport> {
        let opened = self.opened.as_ref()?;
        let owner = Producer::around(
            Rc::clone(&opened.producer.intrinsics),
            opened.producer.canonical.clone(),
        );
        let (executable, warnings) = keys
            .load_over(&*self.store, opened, owner)
            .and_then(|decoded| {
                super::Executable::cached(decoded, source, limits)
            })
            .ok()?;
        Some(super::code::script_report(
            source,
            Vec::new(),
            warnings,
            Some(executable),
        ))
    }

    /// Put the entries of a script checked over `prelude`.
    fn put(&self, keys: &Keys, prelude: &Prelude, report: &CheckedReport) {
        // The entry holds a producer into which nothing is published.
        let producing = self.producing.get_or_init(|| {
            keys.put_producer(
                &*self.store,
                &prelude.producer(),
                prelude.charges,
            )
        });
        if let Some(producing) = producing {
            super::Executable::keep(keys, &*self.store, producing, report);
        }
    }
}

/// A host's scripts, checked one after another, sharing the Prelude and,
/// among scripts with no files, a check of the host declarations with the
/// comparisons of Prelude types made against it.
///
/// [`Executable::check_script`](super::Executable::check_script) and
/// [`Executable::check_prepared_script`](super::Executable::check_prepared_script)
/// do the same work for every script. A host that checks many scripts
/// makes one `Scripts` and calls [`check`](Self::check) for each.
///
/// What is done once for the value, in [`Scripts::new`]: the limits of the
/// host declarations are checked, and the Prelude is checked on its own
/// and its text is parsed. What is done once and kept: the check of the
/// host declarations, made by the first script with no files of its own
/// and no syntax, name or type error (a script with one does not reach
/// it, and after a check that is refused the next script checks again).
/// That check covers the Prelude module again together with the host's
/// modules, so the Prelude module is checked a second time there. Kept
/// beside it: each comparison of a Prelude type, as checked with the host
/// declarations, with the Prelude checked on its own, made by the first
/// script that reaches it and passes it (types a script declares are not
/// compared). A later script is charged what that check and those
/// comparisons charged; where such a charge does not fit its limits, it
/// does the work itself and names the bound it would name alone. What is
/// done for every script: its own check, its compile and its publication,
/// the comparisons of Prelude members it needs, and a copy of the
/// Prelude's declarations. A script that brings files has its declarations
/// checked with them, as `check_script` does, and so pays that check,
/// Prelude module included, and the comparisons of Prelude types again.
///
/// A value made with a [`Store`] ([`Scripts::with_store`],
/// [`Scripts::with_prepared_store`]) does none of this for a script whose
/// check the store holds: it decodes the script and, once for all of them,
/// the Prelude and the host declarations.
///
/// Each script is published by its own producer, so checking one script
/// never leaves the executable of another out of date. A report equals
/// the one `check_script` gives for the same inputs, in any order of
/// checking and after a script that failed: its charges are those of a
/// check made alone.
///
/// # Examples
///
/// ```
/// # use fipe_admit::admit::Scripts;
/// # use fipe_check::check;
/// # use fipe_semantic::decl::Declarations;
/// let scripts = Scripts::new(
///     Declarations::new(), Default::default(), Default::default(),
/// ).unwrap();
/// for text in ["1 + 1", "2 + 2"] {
///     let report = scripts
///         .check(text, "main", vec![], check::Options::default())
///         .unwrap();
///     assert!(report.diagnostics().is_empty());
///     assert!(report.into_executable().is_some());
/// }
/// ```
pub struct Scripts {
    host: Host,
    /// Made with the value, or with a store that holds the Prelude by the
    /// first script that is not in it.
    prelude: OnceCell<Prelude>,
    stored: Option<Stored>,
    shared: Rc<SharedDeclarations>,
    declaration_limits: super::super::Limits,
    limits: super::super::ProducerLimits,
}

impl Scripts {
    /// What checking the kept host declarations charged.
    #[cfg(test)]
    pub(super) fn kept_charges(&self) -> Option<Charges> {
        self.shared.0.get().map(|kept| kept.charges)
    }

    /// What each kept comparison charged.
    #[cfg(test)]
    pub(super) fn kept_comparisons(&self) -> Vec<Charges> {
        self.shared.0.get().map_or_else(Vec::new, |kept| {
            kept.compared.borrow().values().copied().collect()
        })
    }

    /// Scripts over the host `declarations`, which are checked for their
    /// limits here, with the Prelude on its own.
    ///
    /// # Errors
    ///
    /// As [`Executable::check_script`](super::Executable::check_script)
    /// gives for the declarations: `InvalidDeclarations`, or
    /// `LimitExceeded` for `declaration_limits` or `limits`.
    pub fn new(
        declarations: Declarations,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
    ) -> Result<Self, PrepareError> {
        Self::over(
            Host::Declarations(Box::new(declarations)),
            declaration_limits,
            limits,
            None,
        )
    }

    /// Scripts over the declarations and owner-local imports of
    /// `prepared`.
    ///
    /// # Errors
    ///
    /// As [`Self::new`]. The Prelude is checked here, before any script
    /// is seen, so with limits too small for it a script that brings a
    /// file named like a prepared source is not refused for that name:
    /// the limit error is given, where `check_prepared_script` gives
    /// `InvalidSource` for the name first.
    ///
    /// # Examples
    ///
    /// ```
    /// # use fipe_admit::admit::{PrepareError, Scripts};
    /// # use fipe_library::library;
    /// fn scripts(input: library::Prepared) -> Result<(), PrepareError> {
    ///     let scripts =
    ///         Scripts::with_prepared(input, Default::default(), Default::default())?;
    ///     scripts.check("1", "main", vec![], Default::default())?;
    ///     Ok(())
    /// }
    /// ```
    pub fn with_prepared(
        prepared: Prepared,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
    ) -> Result<Self, PrepareError> {
        Self::over(Host::Prepared(prepared), declaration_limits, limits, None)
    }

    /// As [`Self::new`], with a store: [`Self::check`] reads a script from
    /// `store` when an earlier check with equal inputs on this build put it
    /// there. Otherwise it checks the script, and puts it there if it has
    /// no diagnostic.
    ///
    /// Whether the value reads at all is settled here. When `store` holds
    /// no Prelude that can be used, as at a first start, the value reads
    /// nothing: it checks and puts every script given to it, the same one a
    /// second time too, for the next start. When `store` holds the Prelude,
    /// each check looks for its script there, and so also finds one that
    /// this value put.
    ///
    /// Either way the report is that of a cold check, with its charges, and
    /// the entries are those of
    /// [`check_script_cached`](super::Executable::check_script_cached). The
    /// checked Prelude is decoded once for the value, and so are the host
    /// declarations for the scripts with no files. A script that brings
    /// files has an entry of its declarations of its own. When the store
    /// holds every script nothing is checked, the Prelude included.
    ///
    /// # Errors
    ///
    /// As [`Self::new`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use fipe_admit::admit::{Scripts, Store};
    /// # use fipe_semantic::decl::Declarations;
    /// use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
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
    /// let store = Rc::new(Memory::default());
    /// // The second boot puts nothing.
    /// for _ in 0..2 {
    ///     let scripts = Scripts::with_store(
    ///         Declarations::new(), Default::default(), Default::default(), store.clone(),
    ///     ).unwrap();
    ///     for text in ["1 + 1", "2 + 2"] {
    ///         let report = scripts.check(text, "main", vec![], Default::default()).unwrap();
    ///         assert!(report.into_executable().is_some());
    ///     }
    /// }
    /// // The Prelude, the host declarations and two scripts.
    /// assert_eq!(store.0.borrow().len(), 4);
    /// ```
    pub fn with_store(
        declarations: Declarations,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
        store: Rc<dyn Store>,
    ) -> Result<Self, PrepareError> {
        Self::over(
            Host::Declarations(Box::new(declarations)),
            declaration_limits,
            limits,
            Some(store),
        )
    }

    /// As [`Self::with_store`], over a prepared library: the reports are
    /// those of [`Self::with_prepared`] and the entries those of
    /// [`check_prepared_script_cached`](super::Executable::check_prepared_script_cached).
    ///
    /// # Errors
    ///
    /// As [`Self::with_prepared`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use fipe_admit::admit::{PrepareError, Scripts, Store};
    /// # use fipe_library::library;
    /// use std::rc::Rc;
    /// fn boot(input: library::Prepared, store: Rc<dyn Store>) -> Result<(), PrepareError> {
    ///     let scripts = Scripts::with_prepared_store(
    ///         input, Default::default(), Default::default(), store,
    ///     )?;
    ///     scripts.check("1", "main", vec![], Default::default())?;
    ///     Ok(())
    /// }
    /// ```
    pub fn with_prepared_store(
        prepared: Prepared,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
        store: Rc<dyn Store>,
    ) -> Result<Self, PrepareError> {
        Self::over(
            Host::Prepared(prepared),
            declaration_limits,
            limits,
            Some(store),
        )
    }

    fn over(
        host: Host,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
        store: Option<Rc<dyn Store>>,
    ) -> Result<Self, PrepareError> {
        let stored = store.map(|store| {
            Stored::open(store, host.input().0, declaration_limits, limits)
        });
        let opened = stored.as_ref().is_some_and(|s| s.opened.is_some());
        let scripts = Self {
            host,
            prelude: OnceCell::new(),
            stored,
            shared: Rc::default(),
            declaration_limits,
            limits,
        };
        // Limits too small for the declarations or the Prelude are refused
        // here. An entry of the Prelude that fits them shows they are not.
        if !opened {
            scripts.prelude()?;
        }
        Ok(scripts)
    }

    fn prelude(&self) -> Result<&Prelude, PrepareError> {
        if let Some(prelude) = self.prelude.get() {
            return Ok(prelude);
        }
        let (intrinsics, canonical, charges) = Producer::prelude(
            self.host.input().0,
            None,
            self.declaration_limits,
            self.limits,
        )?;
        Ok(self.prelude.get_or_init(|| Prelude {
            intrinsics,
            canonical,
            charges,
        }))
    }

    /// Check `source` as a script, with the result of
    /// [`Executable::check_script`](super::Executable::check_script) (or
    /// of `check_prepared_script` when made by [`Self::with_prepared`])
    /// for the same inputs.
    ///
    /// # Errors
    ///
    /// As `check_script`.
    pub fn check(
        &self,
        source: &str,
        home: &str,
        files_text: Vec<(String, String)>,
        options: check::Options,
    ) -> Result<CheckedReport, PrepareError> {
        let input = self.host.input();
        if let Some(prepared) = input.1 {
            super::code::refuse_selected(prepared, &files_text)?;
        }
        let stored = self.stored.as_ref().map(|stored| {
            let keys = Keys::digested(
                &stored.digest,
                input.1,
                &files_text,
                source,
                home,
                options,
                self.declaration_limits,
            );
            (stored, keys)
        });
        if let Some(report) = stored
            .as_ref()
            .and_then(|(stored, keys)| stored.read(keys, source, self.limits))
        {
            return Ok(report);
        }
        let shared = files_text.is_empty().then(|| Rc::clone(&self.shared));
        let prelude = self.prelude()?;
        let owner = prelude.producer();
        let report = super::Executable::script_sharing(
            &owner,
            shared,
            source,
            home,
            files_text,
            input,
            options,
            self.declaration_limits,
            self.limits,
        )?;
        if let Some((stored, keys)) = &stored {
            stored.put(keys, prelude, &report);
        }
        Ok(report)
    }
}
