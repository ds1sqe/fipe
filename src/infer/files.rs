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
    prepared: Option<crate::library::Prepared>,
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

    pub fn with_prepared(prepared: crate::library::Prepared) -> Self {
        let mut cache = Self::new();
        cache.prepared = Some(prepared);
        cache
    }

    pub const fn sources<'a>(
        &'a self,
        files: &'a [(String, Module)],
    ) -> crate::library::SourceContext<'a> {
        crate::library::SourceContext::new(files, self.prepared.as_ref())
    }

    pub const fn has_prepared_sources(&self) -> bool {
        self.prepared.is_some()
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
    let (resolved, resolve_errors) = if cache.has_prepared_sources() {
        resolve::resolve_used_sources(
            module,
            declarations,
            cache.sources(files),
            stem,
        )
    } else {
        resolve::resolve_used(module, declarations, files, stem)
    };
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
mod documentation_tests {
    use super::*;
    use alloc::format;

    fn evidence(cache: &FileCache) -> String {
        format!(
            "{:?}",
            (
                &*cache.expressions.borrow(),
                &*cache.files.borrow(),
                &*cache.values.borrow(),
                &*cache.constructors.borrow(),
                &*cache.constructor_uses.borrow(),
                &*cache.constructor_scopes.borrow(),
                &*cache.used.borrow(),
            )
        )
    }

    #[test]
    fn successful_and_failed_doc_queries_leave_every_cache_tracker_unchanged() {
        let mut declarations = Declarations::new();
        declarations.module("probe", "pub echo: I64 -> I64\npub type B { pub n: I64 }\npub type A { pub seed: I64 }\nimpl A { pub step: (self: Self) -> (n: I64 = (echo 7)) -> B = self n => B n }\npub value: A").unwrap();
        let source = "## Module.\n\nuse probe\nx = probe.value\n## [`x.step.n`] [`x.step.missing`]\nend = x";
        let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
        let (resolved, errors) =
            resolve::resolve_partial(&module, &declarations, &[]);
        assert!(errors.is_empty());
        let cache = FileCache::new();
        // Keep an active constructor dependency collector to detect accidental writes.
        cache.constructor_scopes.borrow_mut().push((
            (crate::resolve::Origin::This, crate::token::Span::default()),
            alloc::collections::BTreeSet::default(),
        ));
        let (mut typed, errors) = super::super::run(
            &module,
            &resolved,
            &declarations,
            &[],
            None,
            (&[], &cache),
            usize::MAX,
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert!(
            typed.documentation[0].issues.is_empty(),
            "{:?}",
            typed.documentation
        );
        assert!(!typed.documentation[1].issues.is_empty());
        let with = evidence(&cache);
        let plain =
            crate::parse::parse(crate::lex::lex(&source.replace("[`", "(`")))
                .unwrap();
        let (resolved, errors) =
            resolve::resolve_partial(&plain, &declarations, &[]);
        assert!(errors.is_empty());
        let cache = FileCache::new();
        cache.constructor_scopes.borrow_mut().push((
            (crate::resolve::Origin::This, crate::token::Span::default()),
            alloc::collections::BTreeSet::default(),
        ));
        let (without, errors) = super::super::run(
            &plain,
            &resolved,
            &declarations,
            &[],
            None,
            (&[], &cache),
            usize::MAX,
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(with, evidence(&cache));
        typed.documentation.clear();
        assert_eq!(typed, without);
    }
}

#[cfg(test)]
mod teardown_tests {
    extern crate std;
    use super::*;

    #[test]
    fn deeply_nested_cached_file_drops_with_constant_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let (typed, innermost) = crate::typed::deep_typed_chain(20_000);
                let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
                let resolved = Rc::new(
                    resolve::resolve(&module, &Declarations::new(), &[])
                        .unwrap(),
                );
                let cache = FileCache::default();
                cache.files.borrow_mut().insert(
                    String::from("deep"),
                    CheckedFile {
                        resolved,
                        typed,
                        resolve_errors: Vec::new(),
                        type_errors: Vec::new(),
                    },
                );
                drop(cache);
                assert!(innermost.upgrade().is_none());
            })
            .unwrap()
            .join()
            .unwrap();
    }
    /// A moved-out clone that becomes the last owner drops without the cache.
    #[test]
    fn bare_checked_file_drops_a_long_declared_chain_with_constant_stack() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let (typed, innermost) = crate::typed::deep_typed_chain(20_000);
                let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
                let file = CheckedFile {
                    resolved: Rc::new(
                        resolve::resolve(&module, &Declarations::new(), &[])
                            .unwrap(),
                    ),
                    typed,
                    resolve_errors: Vec::new(),
                    type_errors: Vec::new(),
                };
                drop(file);
                assert!(innermost.upgrade().is_none());
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod prepared_cache_tests {
    use super::*;
    use crate::{
        library::{self, Binding, Limits, Source},
        resolve::Origin,
    };

    #[test]
    fn retained_entries_keep_their_context_and_replacement_rechecks() {
        let prepare = |text| {
            library::prepare_bound(
                &[
                    Source {
                        name: "owner",
                        text: "use leaf\npub get = leaf.value",
                        dependencies: &["original"],
                    },
                    Source {
                        name: "original",
                        text,
                        dependencies: &[],
                    },
                ],
                &["owner"],
                &Declarations::new(),
                Limits {
                    modules: 2,
                    source_bytes: 1024,
                },
                &[Binding {
                    owner: "owner",
                    local: "leaf",
                    target: "original",
                }],
            )
            .unwrap()
        };
        let old = prepare("pub value = 7");
        let cache = FileCache::with_prepared(old.clone());
        let checked =
            check_file("owner", old.declarations(), old.modules(), &cache, &[])
                .unwrap();
        let origin = Origin::File("owner".into());
        cache.record(
            (origin.clone(), 0),
            crate::typed::DeclaredExpression {
                origin: origin.clone(),
                value: crate::ast::ExprId(0),
                resolved: checked.resolved.clone(),
                typed: checked.typed.clone().into(),
            },
        );
        cache
            .values
            .borrow_mut()
            .insert((origin.clone(), "get".into()), DeclaredValue::Failed);
        cache.constructors.borrow_mut().insert(
            (origin, crate::token::Span::default()),
            Constructor::Failed,
        );
        cache.end_unit();
        assert!(cache.files.borrow().is_empty());
        assert!(!cache.expressions.borrow().is_empty());
        assert!(!cache.values.borrow().is_empty());
        assert!(!cache.constructors.borrow().is_empty());
        let inherited = cache.inherit();
        let (_, errors) = crate::resolve::resolve_used_sources(
            &old.modules().last().unwrap().1,
            old.declarations(),
            inherited.sources(old.modules()),
            "owner",
        );
        assert!(errors.is_empty(), "{errors:?}");
        let replacement = prepare("pub value = \"new\"");
        let fresh = FileCache::with_prepared(replacement.clone());
        assert!(fresh.expressions.borrow().is_empty());
        assert!(fresh.values.borrow().is_empty());
        assert!(fresh.constructors.borrow().is_empty());
        let rechecked = check_file(
            "owner",
            replacement.declarations(),
            replacement.modules(),
            &fresh,
            &[],
        )
        .unwrap();
        assert!(rechecked.resolve_errors.is_empty());
        assert!(rechecked.type_errors.is_empty());
        assert_ne!(checked.typed.bindings, rechecked.typed.bindings);
    }
}
