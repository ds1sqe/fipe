use super::{
    lower::{self, SelfKind, Vars},
    Infer,
};
use crate::{
    ast::{Entry, ItemKind, Module},
    decl::{
        claims, constructor_collisions, docs, resource_errors, spots,
        unchecked::scan, valid_module_name, Declarations, Error, Namespace,
        Origin, Reason, PRELUDE,
    },
    lex::lex,
    parse::parse,
    token::Span,
    typed::diagnostic::{Error as InferenceError, Reason as InferenceReason},
    typed::files::FileCache,
    types::{Obligation, Type},
};
use alloc::{string::String, vec::Vec};

impl Declarations {
    /// The prelude alone.
    ///
    /// # Panics
    /// If the bundled prelude does not parse, which is a crate defect.
    #[must_use]
    pub fn new() -> Self {
        let prelude = Namespace::parse("prelude", PRELUDE)
            .unwrap_or_else(|errors| panic!("prelude: {errors:?}"));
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
                self.modules.push(Namespace {
                    name: String::from(parent),
                    module: Module::default(),
                    types: Vec::new(),
                    values: Vec::new(),
                });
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
            errors
                .into_iter()
                .map(|error| Error {
                    span: error.span,
                    reason: Reason::Syntax(error.reason),
                })
                .collect::<Vec<_>>()
        })?;
        let mut namespace = Self {
            name: String::from(name),
            module,
            types: Vec::new(),
            values: Vec::new(),
        };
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
                            problem: match e.reason {
                                InferenceReason::Mismatch {
                                    expected,
                                    actual,
                                    ..
                                } => alloc::format!(
                                    "expected {}, found {}",
                                    expected.beside(&actual),
                                    actual.beside(&expected)
                                ),
                                _ => String::from(
                                    "supplied member type does not meet claim",
                                ),
                            },
                        },
                    }),
            );
        }
        if errors.is_empty() {
            Ok(namespace)
        } else {
            Err(errors)
        }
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
        _ => unreachable!(),
    };
    let module = &namespace.module;
    let (resolved, _) =
        crate::resolve::resolve_partial(&Module::default(), declarations, &[]);
    let cache = FileCache::default();
    let mut infer =
        Infer::new(module, &resolved, declarations, &[], None, &[], &cache);
    let scope = lower::Scope::Declared { module, origin };
    for entry in &module.entries {
        if let Entry::Item(crate::ast::Item {
            kind:
                ItemKind::Impl {
                    target,
                    claim: Some(claim),
                    ..
                },
            span,
            ..
        }) = entry
        {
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
                if let Some((parameters, _)) =
                    infer.type_item(module, &name.name)
                {
                    while arguments.len() < parameters.len() {
                        arguments.push(infer.fresh());
                    }
                }
            }
            vars.self_kind = lower::SelfKind::Type(head.clone());
            let class = infer.lower(&scope, *claim, &mut vars);
            infer.check_supplied_claim(&head, &class, *span);
        }
    }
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
                            _ => None,
                        })
                    else {
                        continue;
                    };
                    let receiver = self.claim_receiver(class, head, &text);
                    let actual = self.supplied_claim_type(
                        module, &scope, head, *ty, name.span, receiver,
                    );
                    let expected = self
                        .universal_member(class, head, expected, &actual.ty);
                    self.check_claim_qualifiers(
                        head,
                        class,
                        &text,
                        (&expected, &expected),
                        &actual,
                        name.span,
                    );
                    self.check_member_type(
                        &expected,
                        &actual.ty,
                        (span, span),
                        None,
                    );
                }
            }
        }
    }
}
