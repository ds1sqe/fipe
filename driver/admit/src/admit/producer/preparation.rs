#![deny(clippy::wildcard_enum_match_arm)]

//! One preparation attempt checks declarations and Prelude selectors, installs compile-time intrinsics and prepares a catalog and compiled roots.

use super::catalog::{Catalog, Generations};
use super::{CheckedDeclarationsKey, Compared, Producer};
use crate::check::Preparation;
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::{RunBound, RunMeter};
use crate::resolve::sources::SourceContext;
use crate::value::copy::{prepare_error, tables::TableCopy, Copier};
use crate::{capture::requirements, compile::admission::compile, hir};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::cell::{OnceCell, RefCell};

fn charge_prelude_declarations(
    declarations: &crate::decl::Declarations,
    meter: &RunMeter,
) -> Result<(), super::PrepareError> {
    for entry in &declarations.prelude.module.entries {
        meter
            .work(1)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        if let crate::ast::Entry::Item(crate::ast::Item {
            kind: crate::ast::ItemKind::Impl { members, .. },
            ..
        }) = entry
        {
            meter
                .work(u64::try_from(members.len()).map_err(|_| {
                    super::PrepareError::LimitExceeded {
                        bound: meter.refuse(RunBound::Work),
                    }
                })?)
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
        }
    }
    Ok(())
}
fn prelude_selector_at(
    checked_declarations: &CheckedDeclarations,
    site: crate::token::Span,
    meter: &RunMeter,
) -> Result<Option<usize>, super::PrepareError> {
    let mut selected = None;
    for (index, source) in checked_declarations.members().iter().enumerate() {
        meter
            .work(1)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        if source.member.origin == crate::resolve::Origin::Prelude
            && source.member.declaration == site
            && selected.replace(index).is_some()
        {
            return Err(super::PrepareError::InvalidSource { site });
        }
    }
    Ok(selected)
}
pub(super) fn capture_prelude_selectors(
    declarations: &crate::decl::Declarations,
    checked_declarations: &CheckedDeclarations,
    meter: &RunMeter,
) -> Result<Vec<Option<usize>>, super::PrepareError> {
    charge_prelude_declarations(declarations, meter)?;
    meter
        .nodes(1)
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
    let mut selected = Vec::new();
    for name in crate::lowering::declaration_names(&declarations.prelude.module)
    {
        meter
            .edges(1)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        selected.push(prelude_selector_at(
            checked_declarations,
            name.span,
            meter,
        )?);
    }
    Ok(selected)
}

/// A prepared line: its catalog, compiled program, roots and next generation.
pub(super) type Prepared = (
    Rc<Catalog>,
    Option<crate::compile::admission::Compiled>,
    Vec<usize>,
    u64,
);

/// Copy the checked tables into a new catalog under `owner`'s next
/// revision and compile `unit`'s roots against them. Publishes nothing.
pub(super) fn prepare(
    owner: &Producer,
    declarations: &crate::decl::Declarations,
    sources: SourceContext<'_>,
    tables: Option<&hir::Tables>,
    source: &str,
    unit: Option<&hir::Unit>,
    context: &CompileContext,
) -> Result<Prepared, super::PrepareError> {
    let meter = Rc::clone(&context.meter);
    let checked_declarations = context.original(declarations, sources)?;
    let roots = unit
        .map(|unit| {
            Copier {
                meter: Rc::clone(&meter),
            }
            .scalars(&unit.main)
        })
        .transpose()
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?
        .unwrap_or_default();
    let mut compiled = unit
        .map(|unit| compile(unit, Rc::clone(&meter), requirements))
        .transpose()
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
    let prepared = (|| {
        let copied = tables
            .map_or_else(
                || {
                    Copier {
                        meter: Rc::clone(&meter),
                    }
                    .tables(&hir::Tables::default())
                },
                |tables| {
                    Copier {
                        meter: Rc::clone(&meter),
                    }
                    .tables(tables)
                },
            )
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let mut copied = TableCopy(copied);
        let state = owner.published.borrow();
        let revision = state.next_revision;
        revision
            .checked_add(1)
            .ok_or(super::PrepareError::RevisionExhausted)?;
        let mut next = state.next_generation;
        let generations = Generations::extend(
            &copied.0,
            state.latest.as_ref().map(|catalog| &catalog.generations),
            &mut next,
            &meter,
        )
        .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        meter
            .work(u64::try_from(source.len()).unwrap_or(u64::MAX))
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let prelude_selectors = capture_prelude_selectors(
            declarations,
            &checked_declarations,
            &meter,
        )?;
        let catalog = Rc::new(Catalog {
            compared: Box::default(),
            prelude_selectors,
            tables: Rc::new(RefCell::new(core::mem::take(&mut copied.0))),
            checked_declarations,
            generations,
            revision,
            source: Box::from(source),
        });
        Ok((catalog, next))
    })();
    match prepared {
        Ok((catalog, next)) => Ok((catalog, compiled, roots, next)),
        Err(error) => {
            if let Some(compiled) = &mut compiled {
                crate::mir::shape::drain_program(&mut compiled.program);
            }
            Err(error)
        }
    }
}

/// One preparation attempt shares its original checked context between the
/// original compile evaluator and publication; loaded replies create a new one.
pub struct CompileContext {
    owner: Rc<Producer>,
    pub(super) meter: Rc<RunMeter>,
    pub(super) limits: super::Limits,
    pub(super) checked_declarations: OnceCell<Rc<CheckedDeclarations>>,
    /// The key for declarations checked afresh during this attempt.
    /// The producer receives it only when the attempt commits.
    pub(super) built: RefCell<Option<CheckedDeclarationsKey>>,
    /// Comparisons staged against these checked declarations.
    pub(super) compared: RefCell<Compared>,
    prelude: OnceCell<Rc<crate::value::Prelude>>,
    natives: OnceCell<Rc<crate::vm::Natives>>,
    pub(super) error: RefCell<Option<super::PrepareError>>,
    /// The host declarations, and the comparisons against them, that a
    /// `Scripts` shares among its scripts.
    pub(super) shared: Option<Rc<super::scripts::SharedDeclarations>>,
}
impl CompileContext {
    pub(super) const fn new(
        owner: Rc<Producer>,
        meter: Rc<RunMeter>,
        limits: super::Limits,
    ) -> Self {
        Self {
            owner,
            meter,
            limits,
            checked_declarations: OnceCell::new(),
            built: RefCell::new(None),
            compared: RefCell::new(Compared {
                builtins: BTreeSet::new(),
                declarations: BTreeMap::new(),
            }),
            prelude: OnceCell::new(),
            natives: OnceCell::new(),
            error: RefCell::new(None),
            shared: None,
        }
    }
    fn remember(&self, error: super::PrepareError) {
        let mut first = self.error.borrow_mut();
        if first.is_none() {
            *first = Some(error);
        }
    }
    pub(super) fn original(
        &self,
        declarations: &crate::decl::Declarations,
        sources: SourceContext<'_>,
    ) -> Result<Rc<CheckedDeclarations>, super::PrepareError> {
        if let Some(checked_declarations) = self.checked_declarations.get() {
            return Ok(Rc::clone(checked_declarations));
        }
        // The line that committed these declarations already paid for
        // checking them. Reuse costs this attempt nothing (C9).
        if let Some(checked_declarations) =
            self.owner.recall(declarations, sources.files, self.limits)
        {
            let _ = self
                .checked_declarations
                .set(Rc::clone(&checked_declarations));
            return Ok(checked_declarations);
        }
        let shared = self.shared.as_deref();
        if let Some(checked_declarations) =
            shared.and_then(|shared| shared.replay(&self.meter))
        {
            let _ = self
                .checked_declarations
                .set(Rc::clone(&checked_declarations));
            return Ok(checked_declarations);
        }
        #[cfg(test)]
        super::HOST_CHECKS.with(|n| n.set(n.get() + 1));
        let before = self.meter.charges();
        let checked_declarations =
            crate::infer::declarations::check_context_bounded(
                declarations,
                sources,
                self.limits,
                Rc::clone(&self.meter),
            )
            .map_err(|error| prepare_error(error, &self.meter))?;
        let checked_declarations = Rc::new(checked_declarations);
        if let Some(shared) = shared {
            shared.keep(&checked_declarations, before, self.meter.charges());
        }
        let _ = self
            .checked_declarations
            .set(Rc::clone(&checked_declarations));
        *self.built.borrow_mut() =
            Some((declarations.clone(), sources.files.to_vec()));
        Ok(checked_declarations)
    }
    /// Look up a comparison against these checked declarations in the
    /// producer's committed entry. Ignore this attempt's staged results
    /// so it pays for every comparison it makes, including repeats,
    /// just as it would without the cache (C9).
    fn known<T>(
        &self,
        checked_declarations: &CheckedDeclarations,
        find: impl Fn(&Compared) -> Option<T>,
    ) -> Option<T> {
        #[cfg(test)]
        if !self.owner.reuse.get() {
            return None;
        }
        let remembered = self.owner.remembered.borrow();
        remembered
            .as_ref()
            .filter(|entry| {
                core::ptr::eq(
                    Rc::as_ptr(&entry.checked_declarations),
                    checked_declarations,
                )
            })
            .and_then(|entry| find(&entry.compared))
    }
    /// Stage a comparison for `commit` only if it used this attempt's
    /// own checked declarations.
    pub(super) fn stage(
        &self,
        checked_declarations: &CheckedDeclarations,
        record: impl FnOnce(&mut Compared),
    ) {
        if self.checked_declarations.get().is_some_and(|own| {
            core::ptr::eq(Rc::as_ptr(own), checked_declarations)
        }) {
            record(&mut self.compared.borrow_mut());
        }
    }
    fn prelude(
        &self,
        tables: &hir::Tables,
    ) -> Result<Rc<crate::value::Prelude>, super::PrepareError> {
        if let Some(prelude) = self.prelude.get() {
            return Ok(Rc::clone(prelude));
        }
        let prelude = super::machine::checked_prelude(tables, &self.meter)
            .map_err(|bound| super::PrepareError::LimitExceeded { bound })?;
        let _ = self.prelude.set(Rc::clone(&prelude));
        Ok(prelude)
    }
    fn source_selector(
        &self,
        declarations: &crate::decl::Declarations,
        checked_declarations: &CheckedDeclarations,
        declaration: &hir::Declaration,
    ) -> Result<usize, super::PrepareError> {
        charge_prelude_declarations(declarations, &self.meter)?;
        let original =
            crate::lowering::declaration_names(&declarations.prelude.module)
                .nth(declaration.index)
                .ok_or_else(|| super::PrepareError::InvalidSource {
                    site: crate::token::Span::default(),
                })?;
        prelude_selector_at(checked_declarations, original.span, &self.meter)?
            .ok_or(super::PrepareError::InvalidSource {
                site: original.span,
            })
    }
    fn compatible_declaration(
        &self,
        declarations: &crate::decl::Declarations,
        checked_declarations: &CheckedDeclarations,
        declaration: &hir::Declaration,
    ) -> Result<bool, super::PrepareError> {
        if let Some(known) = self.known(checked_declarations, |compared| {
            compared.declarations.get(&declaration.index).copied()
        }) {
            return Ok(known);
        }
        let known = self.compare_declaration(
            declarations,
            checked_declarations,
            declaration,
        )?;
        self.stage(checked_declarations, |compared| {
            compared.declarations.insert(declaration.index, known);
        });
        Ok(known)
    }
    pub(super) fn compare_declaration(
        &self,
        declarations: &crate::decl::Declarations,
        checked_declarations: &CheckedDeclarations,
        declaration: &hir::Declaration,
    ) -> Result<bool, super::PrepareError> {
        let selected = self.source_selector(
            declarations,
            checked_declarations,
            declaration,
        )?;
        match crate::infer::declarations::corresponding(
            &self.owner.intrinsics,
            checked_declarations,
            selected,
            self.limits,
            Rc::clone(&self.meter),
        ) {
            Ok(_) => Ok(true),
            Err(
                super::Error::MissingMember { .. }
                | super::Error::IncompatibleDeclaration { .. },
            ) => Ok(false),
            Err(
                error @ (super::Error::InvalidContract { .. }
                | super::Error::InvalidMember { .. }
                | super::Error::LimitExceeded { .. }),
            ) => Err(prepare_error(error, &self.meter)),
        }
    }
}

impl Preparation for CompileContext {
    fn representations(
        &self,
        unit: &hir::Unit,
        declarations: &crate::decl::Declarations,
        sources: SourceContext<'_>,
    ) -> Result<(), super::PrepareError> {
        let checked_declarations = self.original(declarations, sources)?;
        let tables = unit.tables();
        let prelude = self.prelude(&tables)?;
        for index in super::machine::prelude_indices(&prelude)
            .into_iter()
            .flatten()
        {
            self.meter.work(1).map_err(|bound| {
                super::PrepareError::LimitExceeded { bound }
            })?;
            let meaning = &tables.meanings[index];
            if self
                .known(&checked_declarations, |compared| {
                    compared.builtins.contains(&meaning.label).then_some(())
                })
                .is_some()
            {
                continue;
            }
            let compare = || {
                #[cfg(test)]
                super::BUILTIN_COMPARISONS.with(|n| n.set(n.get() + 1));
                crate::infer::declarations::compatible_builtin_type(
                    declarations,
                    sources,
                    &checked_declarations,
                    &self.owner.canonical,
                    &self.owner.intrinsics,
                    &meaning.label,
                    &mut crate::meter::declarations::DeclarationMeter::with_run(
                        self.limits,
                        Rc::clone(&self.meter),
                    ),
                )
                .map_err(|error| prepare_error(error, &self.meter))
            };
            match &self.shared {
                Some(shared) => shared.compare(
                    &checked_declarations,
                    &meaning.label,
                    &self.meter,
                    compare,
                )?,
                None => compare()?,
            }
            self.stage(&checked_declarations, |compared| {
                compared.builtins.insert(meaning.label.clone());
            });
        }
        // Prepared literals still depend on their original intrinsic contracts.
        for node in &tables.nodes {
            self.meter.work(1).map_err(|bound| {
                super::PrepareError::LimitExceeded { bound }
            })?;
            if let hir::Kind::Literal {
                reader: Some(reader),
                ..
            } = &node.kind
            {
                if let hir::Kind::Declared(index) = tables.nodes[*reader].kind {
                    let declaration = &tables.declarations[index];
                    if Some(declaration.namespace) == tables.prelude_namespace
                        && !self.compatible_declaration(
                            declarations,
                            &checked_declarations,
                            declaration,
                        )?
                    {
                        return Err(super::PrepareError::InvalidSource {
                            site: node.span,
                        });
                    }
                }
            }
        }
        Ok(())
    }
    fn install(
        &self,
        machine: &mut crate::vm::Machine,
        program: &crate::mir::Program,
        declarations: &crate::decl::Declarations,
        sources: SourceContext<'_>,
    ) -> Result<(), super::PrepareError> {
        let natives = if let Some(natives) = self.natives.get() {
            Rc::clone(natives)
        } else {
            let checked_declarations = self.original(declarations, sources)?;
            let tables = program.tables.borrow();
            self.meter
                .edges(tables.declarations.len())
                .map_err(|bound| super::PrepareError::LimitExceeded {
                    bound,
                })?;
            let mut selected = Vec::new();
            for (index, declaration) in tables.declarations.iter().enumerate() {
                self.meter.work(1).map_err(|bound| {
                    super::PrepareError::LimitExceeded { bound }
                })?;
                if Some(declaration.namespace) == tables.prelude_namespace
                    && crate::vm::Natives::known(&declaration.label)
                    && self.compatible_declaration(
                        declarations,
                        &checked_declarations,
                        declaration,
                    )?
                {
                    selected.push(index);
                }
            }
            let natives = super::machine::checked_natives(
                &tables,
                &selected,
                Rc::clone(&self.meter),
            )
            .map_err(|error| match error {
                crate::vm::natives::CheckedNativeError::Work(()) => {
                    super::PrepareError::LimitExceeded {
                        bound: self.meter.exhausted().unwrap_or(RunBound::Work),
                    }
                }
                crate::vm::natives::CheckedNativeError::InvalidReference(_)
                | crate::vm::natives::CheckedNativeError::Unknown(_) => {
                    super::PrepareError::InvalidSource {
                        site: crate::token::Span::default(),
                    }
                }
            })?;
            let _ = self.natives.set(Rc::clone(&natives));
            natives
        };
        let prelude = self.prelude(&program.tables.borrow())?;
        crate::vm::retained::install_meter(machine, Rc::clone(&self.meter));
        super::machine::install_natives(machine, program, natives);
        super::machine::install_prelude(machine, program, prelude);
        Ok(())
    }
    fn meter(&self) -> &RunMeter {
        &self.meter
    }
    fn shared_meter(&self) -> Rc<RunMeter> {
        Rc::clone(&self.meter)
    }
    fn is_failed(&self) -> bool {
        self.error.borrow().is_some()
    }
    fn failed(&self, error: super::PrepareError) {
        self.remember(error);
    }
}
