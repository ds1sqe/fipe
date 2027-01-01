//! Host command and module declarations, namespace parsing, and checks
//! of declared items and supplied claims.
#![deny(clippy::wildcard_enum_match_arm)]

use super::{
    lower::{self, SelfKind, Vars},
    Infer,
};
use crate::{
    ast::{Entry, ItemKind, Module},
    decl::{
        claims, constructor_collisions, diagnostics, docs, resource_errors,
        spots, unchecked::scan, valid_module_name, Declarations, Error,
        Namespace, Origin, Reason, PRELUDE,
    },
    lex::lex,
    parse::parse,
    token::Span,
    typed::diagnostic::Error as InferenceError,
    typed::files::FileCache,
    types::{Obligation, Type, TypeName},
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::{String, ToString},
    vec::Vec,
};

impl Declarations {
    /// The prelude alone.
    ///
    /// # Panics
    /// If the bundled prelude does not parse, which is a crate defect.
    #[must_use]
    pub fn new() -> Self {
        let prelude =
            Namespace::parse("prelude", PRELUDE).unwrap_or_else(|errors| {
                panic!("{}", diagnostics("prelude", PRELUDE, &errors))
            });
        Self {
            prelude,
            commands: None,
            modules: Vec::new(),
        }
    }

    /// The host's command namespace, replacing any earlier one.
    ///
    /// # Errors
    /// Syntax errors, lines that declare nothing, duplicate names, and
    /// forms the checker does not check yet.
    pub fn commands(&mut self, text: &str) -> Result<(), Vec<Error>> {
        let others: Vec<_> =
            core::iter::once(("prelude", &self.prelude.module))
                .chain(
                    self.modules.iter().map(|m| (m.name.as_str(), &m.module)),
                )
                .collect();
        self.commands = Some(Namespace::parse_in("commands", text, &others)?);
        Ok(())
    }

    /// A host module, replacing an earlier one of the same dotted name.
    /// Missing parents are created as empty namespaces. Every segment must
    /// be a lowercase name; a submodule cannot share a value name in its parent.
    ///
    /// # Errors
    /// Invalid module paths, submodule/value collisions, syntax errors,
    /// lines that declare nothing, duplicate names, and
    /// forms the checker does not check yet.
    pub fn module(&mut self, name: &str, text: &str) -> Result<(), Vec<Error>> {
        let valid = valid_module_name(name);
        if !valid {
            return Err(alloc::vec![Error {
                span: Span::default(),
                reason: Reason::ModuleName {
                    name: String::from(name)
                },
            }]);
        }
        let others: Vec<_> =
            core::iter::once(("prelude", &self.prelude.module))
                .chain(
                    self.modules
                        .iter()
                        .filter(|m| m.name != name)
                        .map(|m| (m.name.as_str(), &m.module)),
                )
                .collect();
        let namespace = Namespace::parse_in(name, text, &others)?;
        let conflict = self
            .module_conflict_with_work(name, &namespace, &mut |_| {
                Ok::<_, core::convert::Infallible>(())
            })
            .unwrap_or_else(|never| match never {});
        if let Some(name) = conflict {
            return Err(alloc::vec![Error {
                span: Span::default(),
                reason: Reason::ModuleConflict { name },
            }]);
        }
        for (at, _) in name.match_indices('.') {
            let parent = &name[..at];
            if self.get_module(parent).is_none() {
                self.modules.push(Namespace::uncollected(
                    parent,
                    Module::default(),
                    "",
                ));
            }
        }
        self.modules.retain(|module| module.name != name);
        self.modules.push(namespace);
        Ok(())
    }
}

impl Default for Declarations {
    fn default() -> Self {
        Self::new()
    }
}

impl Namespace {
    /// # Errors
    /// Syntax errors, lines that declare nothing, duplicate names, and
    /// forms the checker does not check yet.
    ///
    /// # Panics
    /// If the bundled prelude does not parse, a crate defect.
    pub fn parse(name: &str, text: &str) -> Result<Self, Vec<Error>> {
        let prelude = (name != "prelude")
            .then(|| parse(lex(PRELUDE)).expect("bundled prelude parses"));
        let others: Vec<_> = prelude.iter().map(|m| ("prelude", m)).collect();
        Self::parse_in(name, text, &others)
    }

    fn parse_in(
        name: &str,
        text: &str,
        others: &[(&str, &Module)],
    ) -> Result<Self, Vec<Error>> {
        let module = parse(lex(text)).map_err(|errors| {
            let errors = errors
                .into_iter()
                .map(|error| Error {
                    span: error.span,
                    reason: Reason::Syntax(error.reason),
                })
                .collect();
            ordered(errors, text)
        })?;
        let mut namespace = Self::uncollected(name, module, text);
        let mut errors: Vec<Error> = (if name == "prelude" {
            Vec::new()
        } else {
            scan(&namespace.module)
        })
        .into_iter()
        .map(|(span, form)| Error {
            span,
            reason: Reason::NotYetChecked { form },
        })
        .collect();
        errors.extend(resource_errors(&namespace));
        errors.extend(spots::check(&namespace.module));
        docs::check(&namespace.module, &mut errors);
        claims::check(&namespace.module, others, &mut errors);
        for index in 0..namespace.module.entries.len() {
            if let Err(error) = namespace.collect(index) {
                errors.push(error);
            }
        }
        errors.extend(constructor_collisions(&namespace.module));
        if errors.is_empty() {
            let (declarations, origin) = namespace
                .declared_context_with_work(others, &mut |_, _| {
                    Ok::<_, core::convert::Infallible>(())
                })
                .unwrap_or_else(|never| match never {});
            errors.extend(
                self::check_declarations(&declarations, origin)
                    .into_iter()
                    .map(|e| Error {
                        span: e.span,
                        reason: Reason::ClaimBlock {
                            problem: e.reason.declaration_problem(),
                        },
                    }),
            );
        }
        if errors.is_empty() {
            Ok(namespace)
        } else {
            Err(ordered(errors, text))
        }
    }
}

fn ordered(mut errors: Vec<Error>, text: &str) -> Vec<Error> {
    errors.sort_by_key(Error::site);
    errors.dedup_by(|a, b| {
        a.site() == b.site() && a.diagnostic(text).1 == b.diagnostic(text).1
    });
    errors
}

impl super::Reason {
    /// Claim signatures contain no script value to convert or grow.
    pub(super) fn declaration_problem(&self) -> String {
        if let Self::Mismatch {
            expected, actual, ..
        } = self
        {
            return alloc::format!(
                "expected {}, found {}",
                expected.beside(actual),
                actual.beside(expected)
            );
        }
        if matches!(self, Self::NotAFunction) {
            return String::from("the member signature needs a receiver");
        }
        self.to_string()
    }
}

/// A part of a declaration read while lowering another module's types.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Owner {
    name: TypeName,
    part: &'static str,
}

impl Owner {
    fn at(module: &Module, origin: &Origin, span: Span) -> Self {
        let contains =
            |outer: Span| outer.start <= span.start && span.end <= outer.end;
        for entry in &module.entries {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Type {
                name,
                parameters,
                limits,
                ..
            } = &item.kind
            else {
                continue;
            };
            if !contains(item.span) {
                continue;
            }
            let part = if limits.iter().any(|limit| {
                matches!(limit,
                crate::ast::Limit::Member { span, .. } if contains(*span))
            }) {
                "member limit of claim"
            } else if parameters.iter().any(|p| {
                p.default
                    .is_some_and(|id| contains(module.types[id.0].span))
            }) {
                "type default of"
            } else {
                "declaration of"
            };
            return Self {
                name: TypeName {
                    origin: origin.clone(),
                    name: super::last(name),
                },
                part,
            };
        }
        Self {
            name: TypeName {
                origin: origin.clone(),
                name: String::new(),
            },
            part: "declarations of",
        }
    }

    fn describe(&self, detail: &str) -> String {
        let module = match &self.name.origin {
            Origin::Host(name) | Origin::File(name) => name.as_str(),
            Origin::Prelude => "prelude",
            Origin::Commands => "commands",
            Origin::This | Origin::Line(_) => unreachable!(),
        };
        let name = &self.name.name;
        let dot = if name.is_empty() { "" } else { "." };
        alloc::format!("in the {} {module}{dot}{name}: {detail}", self.part)
    }
}

/// The innermost lowering knows where the type is written. Remember
/// its owner until all the file's direct claims are known.
#[derive(Default)]
pub(super) struct ClaimSite {
    sources: BTreeMap<usize, (InferenceError, Owner)>,
}

impl ClaimSite {
    pub(super) fn record(
        &mut self,
        module: &Module,
        origin: &Origin,
        start: usize,
        errors: &[InferenceError],
    ) {
        for (offset, error) in errors.iter().enumerate() {
            self.sources.entry(start + offset).or_insert_with(|| {
                (error.clone(), Owner::at(module, origin, error.span))
            });
        }
    }

    /// A qualifier trial restores its temporary errors. A problem in the
    /// owner's written type belongs to that source even after the trial.
    pub(super) fn restore_sources(&mut self, errors: &mut Vec<InferenceError>) {
        if self.sources.is_empty() {
            return;
        }
        for (_, (error, owner)) in self.sources.split_off(&errors.len()) {
            self.sources.insert(errors.len(), (error.clone(), owner));
            errors.push(error);
        }
    }
}

#[derive(Default)]
struct ClaimSites {
    direct: BTreeMap<TypeName, Span>,
    visits: BTreeMap<usize, (Owner, Span)>,
}

impl ClaimSites {
    fn collect(&mut self, class: &Type, span: Span, site: ClaimSite) {
        if let Type::Named { name, .. } = class {
            self.direct.entry(name.clone()).or_insert(span);
        }
        for (index, (_, owner)) in site.sources {
            self.visits.insert(index, (owner, span));
        }
    }

    fn locate(self, errors: &mut Vec<InferenceError>) {
        if self.visits.is_empty() {
            return;
        }
        let mut seen = BTreeSet::new();
        let mut index = 0;
        errors.retain_mut(|error| {
            let source = self.visits.get(&index);
            index += 1;
            let Some((owner, block)) = source else {
                return true;
            };
            let detail = error.reason.declaration_problem();
            if !seen.insert((owner, detail.clone())) {
                return false;
            }
            error.span =
                self.direct.get(&owner.name).copied().unwrap_or(*block);
            error.reason = super::Reason::Limit {
                message: owner.describe(&detail),
            };
            true
        });
    }
}

pub(super) fn check_declarations(
    declarations: &Declarations,
    origin: Origin,
) -> Vec<InferenceError> {
    let namespace = match &origin {
        Origin::Prelude => &declarations.prelude,
        Origin::Commands => declarations.commands.as_ref().unwrap(),
        Origin::Host(name) => declarations.get_module(name).unwrap(),
        Origin::This | Origin::File(_) | Origin::Line(_) => unreachable!(),
    };
    let module = &namespace.module;
    let (resolved, _) =
        crate::resolve::resolve_partial(&Module::default(), declarations, &[]);
    let cache = FileCache::default();
    let mut infer =
        Infer::new(module, &resolved, declarations, &[], None, &[], &cache);
    let home = origin.clone();
    let scope = lower::Scope::Declared { module, origin };
    let mut sites = ClaimSites::default();
    // A declared module with such a base is refused as it is, with the
    // messages of its bases alone.
    // The Prelude is this crate's own source, and is not counted.
    let refused = if home == Origin::Prelude {
        Vec::new()
    } else {
        infer.refused(module, &home, &mut super::bases::Counter::default())
    };
    if !refused.is_empty() {
        infer.refuse_bases(&refused, Some(&namespace.name));
        return infer.state.errors;
    }
    for entry in &module.entries {
        let Entry::Item(crate::ast::Item {
            kind:
                ItemKind::Impl {
                    target,
                    claim: Some(claim),
                    ..
                },
            span,
            ..
        }) = entry
        else {
            continue;
        };
        let previous = infer.declared_claim.replace(ClaimSite::default());
        let mut vars = lower::Vars::new(lower::SelfKind::None);
        let mut head = infer.lower(&scope, *target, &mut vars);
        // Explicit impl parameters are universal. An omitted target's
        // arguments still come from its member signature (e.g. Vec Literal).
        if matches!(&module.types[target.0].kind, crate::ast::TypeKind::Named { arguments, .. } if !arguments.is_empty())
        {
            let mut variables = Vec::new();
            head.variables(&mut variables);
            let rigid: Vec<_> = variables
                .into_iter()
                .map(|v| (v, Type::Rigid(alloc::format!("claim{}", v.0))))
                .collect();
            head = crate::types::replace(&head, &rigid);
            for (_, ty) in &mut vars.names {
                *ty = crate::types::replace(ty, &rigid);
            }
        }
        if let Type::Named { name, arguments } = &mut head {
            if let Some((parameters, _)) = infer.type_item(module, &name.name) {
                while arguments.len() < parameters.len() {
                    arguments.push(infer.fresh());
                }
            }
        }
        vars.self_kind = lower::SelfKind::Type(head.clone());
        let class = infer.lower(&scope, *claim, &mut vars);
        infer.check_supplied_claim(&head, &class, *span);
        if let Some(site) =
            core::mem::replace(&mut infer.declared_claim, previous)
        {
            sites.collect(&class, *span, site);
        }
    }
    sites.locate(&mut infer.state.errors);
    infer.state.errors
}

impl Infer<'_> {
    pub(super) fn check_supplied_claim(
        &mut self,
        head: &Type,
        class: &Type,
        span: Span,
    ) {
        let Type::Named { name: owner, .. } = head else {
            return;
        };
        if !matches!(
            owner.origin,
            crate::resolve::Origin::Prelude
                | crate::resolve::Origin::Commands
                | crate::resolve::Origin::Host(_)
        ) {
            return;
        }
        let required = self.member_limits(class, head, span, &mut Vec::new());
        for (module, scope) in self.impl_scopes(&owner.origin, &owner.name) {
            for entry in self.type_entries(module, &owner.name) {
                let Entry::Item(item) = entry else { continue };
                let ItemKind::Impl {
                    target,
                    claim: Some(id),
                    members,
                } = &item.kind
                else {
                    continue;
                };
                if super::lower::named(module, *target).as_deref()
                    != Some(&owner.name)
                {
                    continue;
                }
                let mut vars = Vars::new(SelfKind::Type(head.clone()));
                let claim = self.lower(&scope, *id, &mut vars);
                let mut parts = Vec::new();
                self.claim_parts(&claim, head, &mut parts);
                let mut required_parts = Vec::new();
                self.claim_parts(class, head, &mut required_parts);
                let claim = self.claim_type(&claim, head, false);
                if !parts.contains(class) && !required_parts.contains(&claim) {
                    continue;
                }
                for member in members {
                    let crate::ast::ImplMember::Named {
                        name,
                        annotation: Some(ty),
                        value: None,
                        ..
                    } = member
                    else {
                        continue;
                    };
                    let text = super::last(name);
                    let Some(expected) =
                        required.iter().find_map(|r| match r {
                            Obligation::Member { name, ty, .. }
                                if *name == text =>
                            {
                                Some(ty)
                            }
                            Obligation::Claim { .. }
                            | Obligation::Member { .. } => None,
                        })
                    else {
                        continue;
                    };
                    let receiver = self.claim_receiver(class, head, &text);
                    let before = self.state.errors.len();
                    let actual = self.supplied_claim_type(
                        module, &scope, head, *ty, name.span, receiver,
                    );
                    let expected = self
                        .universal_member(class, head, expected, &actual.ty);
                    let problem = self.claim_qualifier_problem(
                        head,
                        class,
                        &text,
                        (&expected, &expected),
                        &actual,
                        name.span,
                    );
                    self.check_declared_member_type(
                        &expected, &actual.ty, span,
                    );
                    // The ordinary comparison reports a signature mismatch
                    // with the original types before the trial made them rigid.
                    if let Some(trial) =
                        problem.filter(|_| self.state.errors.len() == before)
                    {
                        self.error(name.span, trial.declaration_reason());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "declare_text_tests.rs"]
mod text_tests;
