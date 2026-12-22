//! One checked Prelude and one set of checked host declarations for many
//! scripts, each script published by its own producer.

use super::{PrepareError, Producer};
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::{Charges, RunMeter};
use crate::{check, decl::Declarations, library::Prepared};
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::cell::OnceCell;

/// The host declarations of scripts with no files of their own, checked
/// by the first script that needs them, and what that check charged.
#[derive(Default)]
pub struct SharedDeclarations(OnceCell<(Rc<CheckedDeclarations>, Charges)>);
impl SharedDeclarations {
    /// The kept declarations, charging `meter` what checking them charged
    /// the script that did. `None` when none are kept or the charge does
    /// not fit: that script checks them itself and so is refused where a
    /// script checked alone is.
    pub(super) fn replay(
        &self,
        meter: &RunMeter,
    ) -> Option<Rc<CheckedDeclarations>> {
        let (checked, charges) = self.0.get()?;
        (meter.fits(*charges) && meter.reserve(*charges).is_ok())
            .then(|| Rc::clone(checked))
    }
    /// Keep declarations a script checked, with the charges it paid
    /// between `before` and `after`.
    pub(super) fn keep(
        &self,
        checked: &Rc<CheckedDeclarations>,
        before: Charges,
        after: Charges,
    ) {
        let _ = self.0.set((
            Rc::clone(checked),
            Charges {
                nodes: after.nodes - before.nodes,
                edges: after.edges - before.edges,
                members: after.members - before.members,
                work: after.work - before.work,
            },
        ));
    }
}

/// What the host declares: its own declarations, or a prepared library
/// with its owner-local imports.
enum Host {
    Declarations(Box<Declarations>),
    Prepared(Prepared),
}

/// A host's scripts, checked one after another, sharing the Prelude and,
/// among scripts with no files, a check of the host declarations.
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
/// modules, so the Prelude module is checked a second time there. What is
/// done for every script: its own check, its compile and its publication,
/// a comparison of the Prelude types its tables name, as checked with the
/// host declarations, with the Prelude checked on its own (types the
/// script declares are not compared), and a copy of the Prelude's
/// declarations. A script that brings files has its declarations checked
/// with them, as `check_script` does, and so pays that check, Prelude
/// module included, again.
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
    intrinsics: Rc<CheckedDeclarations>,
    /// The empty declarations the Prelude was checked from, copied into
    /// each producer in place of parsing the Prelude text again.
    canonical: Declarations,
    shared: Rc<SharedDeclarations>,
    declaration_limits: super::super::Limits,
    limits: super::super::ProducerLimits,
}

impl Scripts {
    /// What checking the kept host declarations charged.
    #[cfg(test)]
    pub(super) fn kept_charges(&self) -> Option<Charges> {
        self.shared.0.get().map(|(_, charges)| *charges)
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
        Self::over(Host::Prepared(prepared), declaration_limits, limits)
    }

    fn over(
        host: Host,
        declaration_limits: super::super::Limits,
        limits: super::super::ProducerLimits,
    ) -> Result<Self, PrepareError> {
        let declarations = match &host {
            Host::Declarations(declarations) => declarations,
            Host::Prepared(prepared) => prepared.declarations(),
        };
        let (intrinsics, canonical, _) =
            Producer::prelude(declarations, None, declaration_limits, limits)?;
        Ok(Self {
            host,
            intrinsics,
            canonical,
            shared: Rc::default(),
            declaration_limits,
            limits,
        })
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
    ) -> Result<super::CheckedReport, PrepareError> {
        let input = match &self.host {
            Host::Declarations(declarations) => (&**declarations, None),
            Host::Prepared(prepared) => {
                super::code::refuse_selected(prepared, &files_text)?;
                (prepared.declarations(), Some(prepared))
            }
        };
        let shared = files_text.is_empty().then(|| Rc::clone(&self.shared));
        let owner = Producer::around(
            Rc::clone(&self.intrinsics),
            self.canonical.clone(),
        );
        super::Executable::script_sharing(
            &owner,
            shared,
            source,
            home,
            files_text,
            input,
            options,
            self.declaration_limits,
            self.limits,
        )
    }
}
