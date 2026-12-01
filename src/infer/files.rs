//! File checking is shared by every use in one compilation unit.
use super::{Error, Infer};
use crate::{
    ast::Module,
    decl::Declarations,
    resolve::{self, Resolved},
    typed::Typed,
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::cell::RefCell;

type ConstructorKey = (crate::resolve::Origin, crate::token::Span);
type ConstructorScope =
    (ConstructorKey, alloc::collections::BTreeSet<ConstructorKey>);

#[derive(Default)]
pub struct FileCache {
    prepared: Option<crate::resolve::sources::Prepared>,
    pub expressions: RefCell<
        BTreeMap<
            (crate::resolve::Origin, usize),
            crate::typed::DeclaredExpression,
        >,
    >,
    pub files: RefCell<BTreeMap<String, CheckedFile>>,
    pub values:
        RefCell<BTreeMap<(crate::resolve::Origin, String), DeclaredValue>>,
    pub(super) constructors: RefCell<
        BTreeMap<(crate::resolve::Origin, crate::token::Span), Constructor>,
    >,
    constructor_uses: RefCell<
        alloc::collections::BTreeSet<(
            crate::resolve::Origin,
            crate::token::Span,
        )>,
    >,
    pub(super) constructor_scopes: RefCell<Vec<ConstructorScope>>,
    /// The declared expressions this unit read or recorded: what its
    /// typing lists and its lowering emits.
    used:
        RefCell<alloc::collections::BTreeSet<(crate::resolve::Origin, usize)>>,
}

impl core::fmt::Debug for FileCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FileCache")
            .field("prepared", &self.prepared.is_some())
            .field("expressions", &self.expressions.borrow().len())
            .field("files", &self.files.borrow().len())
            .field("values", &self.values.borrow().len())
            .field("used", &self.used.borrow().len())
            .field("constructors", &self.constructors.borrow().len())
            .field(
                "constructor_scopes",
                &self.constructor_scopes.borrow().len(),
            )
            .field("constructor_uses", &self.constructor_uses.borrow().len())
            .finish()
    }
}

impl FileCache {
    pub(crate) fn fresh(
        context: crate::resolve::sources::SourceContext<'_>,
    ) -> Self {
        context
            .prepared
            .cloned()
            .map_or_else(Self::new, Self::with_prepared)
    }

    /// A disposable query owns all mutable caches and dependency trackers.
    pub(super) fn documentation_fork(&self) -> Self {
        Self {
            prepared: self.prepared.clone(),
            expressions: RefCell::new(self.expressions.borrow().clone()),
            files: RefCell::new(self.files.borrow().clone()),
            values: RefCell::new(self.values.borrow().clone()),
            constructors: RefCell::new(self.constructors.borrow().clone()),
            constructor_uses: RefCell::new(
                self.constructor_uses.borrow().clone(),
            ),
            constructor_scopes: RefCell::new(
                self.constructor_scopes.borrow().clone(),
            ),
            used: RefCell::new(self.used.borrow().clone()),
        }
    }

    /// An empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            prepared: None,
            constructors: RefCell::new(BTreeMap::new()),
            constructor_scopes: RefCell::new(Vec::new()),
            constructor_uses: RefCell::new(alloc::collections::BTreeSet::new()),
            expressions: RefCell::new(BTreeMap::new()),
            files: RefCell::new(BTreeMap::new()),
            values: RefCell::new(BTreeMap::new()),
            used: RefCell::new(alloc::collections::BTreeSet::new()),
        }
    }

    pub fn with_prepared(prepared: crate::resolve::sources::Prepared) -> Self {
        let mut cache = Self::new();
        cache.prepared = Some(prepared);
        cache
    }

    pub const fn sources<'a>(
        &'a self,
        files: &'a [(String, Module)],
    ) -> crate::resolve::sources::SourceContext<'a> {
        crate::resolve::sources::SourceContext::new(
            files,
            self.prepared.as_ref(),
        )
    }

    /// A declared expression recorded before, in this unit or an
    /// earlier one of the session, now used by this unit.
    pub fn expression(
        &self,
        key: &(crate::resolve::Origin, usize),
    ) -> Option<crate::typed::DeclaredExpression> {
        let expression = self.expressions.borrow().get(key).cloned()?;
        self.used.borrow_mut().insert(key.clone());
        Some(expression)
    }

    /// Record a declared expression this unit typed.
    pub fn record(
        &self,
        key: (crate::resolve::Origin, usize),
        expression: crate::typed::DeclaredExpression,
    ) {
        self.used.borrow_mut().insert(key.clone());
        self.expressions.borrow_mut().insert(key, expression);
    }

    /// The declared expressions this unit used, in key order.
    #[must_use]
    pub fn used(&self) -> Vec<crate::typed::DeclaredExpression> {
        let expressions = self.expressions.borrow();
        self.used
            .borrow()
            .iter()
            .filter_map(|key| expressions.get(key).cloned())
            .collect()
    }

    pub(super) fn constructor(
        &self,
        key: &(crate::resolve::Origin, crate::token::Span),
    ) -> Option<Constructor> {
        if let Some((_, dependencies)) =
            self.constructor_scopes.borrow_mut().last_mut()
        {
            dependencies.insert(key.clone());
        }
        let found = self.constructors.borrow().get(key).cloned()?;
        self.constructor_uses.borrow_mut().insert(key.clone());
        Some(found)
    }

    pub(super) fn used_constructors(
        &self,
    ) -> Vec<crate::typed::DeclaredConstructor> {
        let constructors = self.constructors.borrow();
        let mut work: Vec<_> =
            self.constructor_uses.borrow().iter().cloned().collect();
        let mut seen = alloc::collections::BTreeSet::new();
        let mut sources = Vec::new();
        while let Some(key) = work.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(Constructor::Checked(_, source)) =
                constructors.get(&key)
            {
                work.extend(source.dependencies.iter().cloned());
                sources.push(source.clone());
            }
        }
        sources
    }

    /// Forget what one unit owns: its files, checked afresh per unit,
    /// its own declared expressions and the values still being checked.
    /// What the other modules declared stays, typed once per session.
    pub fn end_unit(&self) {
        let keep = |origin: &crate::resolve::Origin| {
            *origin != crate::resolve::Origin::This
        };
        self.constructors.borrow_mut().retain(|(origin, _), value| {
            keep(origin) && !matches!(value, Constructor::Checking(_))
        });
        self.constructor_uses.borrow_mut().clear();
        self.constructor_scopes.borrow_mut().clear();
        self.files.borrow_mut().clear();
        self.used.borrow_mut().clear();
        self.expressions
            .borrow_mut()
            .retain(|(origin, _), _| keep(origin));
        self.values.borrow_mut().retain(|(origin, _), value| {
            keep(origin) && !matches!(value, DeclaredValue::Checking)
        });
    }

    /// Drop every declared expression and value whose origin is gone:
    /// a withdrawn line's, or a file it loaded.
    pub fn forget(&self, gone: impl Fn(&crate::resolve::Origin) -> bool) {
        self.constructors
            .borrow_mut()
            .retain(|(origin, _), _| !gone(origin));
        self.constructor_uses
            .borrow_mut()
            .retain(|(origin, _)| !gone(origin));
        self.expressions
            .borrow_mut()
            .retain(|(origin, _), _| !gone(origin));
        self.values
            .borrow_mut()
            .retain(|(origin, _), _| !gone(origin));
    }

    /// A copy of what `end_unit` keeps.
    #[must_use]
    pub fn inherit(&self) -> Self {
        let keep = |origin: &crate::resolve::Origin| {
            *origin != crate::resolve::Origin::This
        };
        Self {
            prepared: self.prepared.clone(),
            constructors: RefCell::new(
                self.constructors
                    .borrow()
                    .iter()
                    .filter(|((origin, _), value)| {
                        keep(origin)
                            && !matches!(value, Constructor::Checking(_))
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
            constructor_uses: RefCell::default(),
            constructor_scopes: RefCell::default(),
            expressions: RefCell::new(
                self.expressions
                    .borrow()
                    .iter()
                    .filter(|((origin, _), _)| keep(origin))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
            files: RefCell::default(),
            used: RefCell::default(),
            values: RefCell::new(
                self.values
                    .borrow()
                    .iter()
                    .filter(|((origin, _), value)| {
                        keep(origin)
                            && !matches!(value, DeclaredValue::Checking)
                    })
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
        }
    }
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub(super) enum Constructor {
    Checking(super::Local),
    Checked(super::Local, crate::typed::DeclaredConstructor),
    Failed,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub enum DeclaredValue {
    Checking,
    Failed,
    Typed(crate::types::Scheme),
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug))]
pub struct CheckedFile {
    pub resolved: Rc<Resolved>,
    pub typed: Rc<Typed>,
    pub resolve_errors: Vec<resolve::Error>,
    pub type_errors: Vec<Error>,
}

// `CheckedFile`'s public fields are moved out across the crate, so it cannot
// have a `Drop`; the cache, the owner every checked file is cloned from,
// drains them iteratively instead.
impl Drop for FileCache {
    fn drop(&mut self) {
        let files = core::mem::take(self.files.get_mut());
        crate::typed::drain_typed(files.into_values().map(|file| file.typed));
    }
}

pub fn check_file(
    stem: &str,
    declarations: &Declarations,
    files: &[(String, Module)],
    cache: &FileCache,
    visiting: &[String],
) -> Option<CheckedFile> {
    if let Some(checked) = cache.files.borrow().get(stem) {
        return Some(checked.clone());
    }
    let (_, module) = files.iter().find(|(name, _)| name == stem)?;
    let (resolved, resolve_errors) = resolve::resolve_used_sources(
        module,
        declarations,
        cache.sources(files),
        stem,
    );
    let mut visiting = visiting.to_vec();
    visiting.push(String::from(stem));
    let (typed, type_errors) = super::run(
        module,
        &resolved,
        declarations,
        files,
        None,
        (&visiting, cache),
        usize::MAX,
    );
    let checked = CheckedFile {
        resolved: Rc::new(resolved),
        typed: Rc::new(typed),
        resolve_errors,
        type_errors,
    };
    cache
        .files
        .borrow_mut()
        .insert(String::from(stem), checked.clone());
    Some(checked)
}

impl Infer<'_> {
    pub(super) fn cached_file(&self, stem: &str) -> Option<CheckedFile> {
        self.file_cache.files.borrow().get(stem).cloned()
    }

    /// A file checked in this unit, or checked now; none inside its
    /// own import cycle.
    pub(super) fn checked_file(&self, stem: &str) -> Option<CheckedFile> {
        if self.visiting.iter().any(|s| s == stem) {
            return None;
        }
        check_file(
            stem,
            self.declarations,
            self.files,
            self.file_cache,
            &self.visiting,
        )
    }

    /// A checked file's top-level bindings as locals, by site, for an
    /// expression of the file typed on its own.
    pub(super) fn file_locals(
        &self,
        stem: &str,
    ) -> Vec<((usize, usize), super::Local)> {
        let Some((checked, (_, module))) = self
            .checked_file(stem)
            .zip(self.files.iter().find(|(name, _)| name == stem))
        else {
            return Vec::new();
        };
        module
            .entries
            .iter()
            .filter_map(|entry| {
                let crate::ast::Entry::Line(id) = entry else {
                    return None;
                };
                let crate::ast::ExprKind::Bind { pattern, value, .. } =
                    &module.expressions[id.0].kind
                else {
                    return None;
                };
                let crate::ast::PatternKind::Name(name) =
                    &module.patterns[pattern.0].kind
                else {
                    return None;
                };
                let scheme = checked.typed.binding(*id)?.clone();
                let heads = match &module.expressions[value.0].kind {
                    crate::ast::ExprKind::Arms(arms) => {
                        Some(super::arms::heads_in(module, arms))
                    }
                    _ => None,
                };
                Some((
                    (name.span.start, name.span.end),
                    super::Local {
                        scheme,
                        heads,
                        owner: None,
                    },
                ))
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "files_documentation_tests.rs"]
mod documentation_tests;

#[cfg(test)]
#[path = "files_teardown_tests.rs"]
mod teardown_tests;

#[cfg(test)]
#[path = "files_prepared_cache_tests.rs"]
mod prepared_cache_tests;
