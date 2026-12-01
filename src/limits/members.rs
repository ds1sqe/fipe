use super::Origin::Line;
use super::{Origin, Pass, Target};
use crate::ast::{Entry, ImplMember, ItemKind};
use alloc::format;
use alloc::vec::Vec;

impl Pass<'_> {
    pub(super) fn pure_target(
        &self,
        target: Option<&Target>,
        visited: &mut Vec<Target>,
    ) -> bool {
        let Some(target) = target else { return true };
        if let Some(pure) = self.purity.borrow().get(target) {
            return *pure;
        }
        if let Target::Local { site } = target {
            if let Some(fact) = self
                .frame
                .and_then(|f| f.facts.get(&(site.start, site.end)))
            {
                return fact.pure;
            }
        }
        let cycles = self.purity_cycles.get();
        let depth = visited.len();
        let pure = self.pure_target_uncached(Some(target), visited);
        visited.truncate(depth);
        if !pure || self.purity_cycles.get() == cycles {
            self.purity.borrow_mut().insert(target.clone(), pure);
        }
        pure
    }

    fn pure_target_uncached(
        &self,
        target: Option<&Target>,
        visited: &mut Vec<Target>,
    ) -> bool {
        let Some(target) = target else {
            return true;
        };
        if visited.contains(target) {
            self.purity_cycles.set(self.purity_cycles.get() + 1);
            return true;
        }
        visited.push(target.clone());
        match target {
            Target::Value {
                origin: Origin::Prelude,
                name,
            } => !matches!(
                name.as_str(),
                "log" | "sin" | "cos" | "atan2" | "hypot"
            ),
            Target::Local { site } => {
                // This line's sites, then the one accepted line whose
                // text holds the site: lines lie in order in the session.
                let found = self
                    .bindings_of(self.module)
                    .site(*site)
                    .map(|value| (self.module, self.resolved, value))
                    .or_else(|| {
                        let frame = self.frame?;
                        let modules = frame.accepted.modules();
                        let after = modules
                            .partition_point(|m| m.span.start <= site.start);
                        let index = after.checked_sub(1)?;
                        let line = frame.lines().get(index)?;
                        line.bindings.site(*site).map(|value| {
                            (&modules[index], &line.resolved, value)
                        })
                    });
                if let Some((module, resolved, value)) = found {
                    self.pure_tree(module, resolved, value, visited)
                } else {
                    true
                }
            }
            Target::Value { origin, name } => {
                let Some(module) = self.owner(origin) else {
                    return false;
                };
                let Some(value) = self.bindings_of(module).name(name) else {
                    return false;
                };
                if *origin == Origin::This {
                    return self.pure_tree(
                        module,
                        self.resolved,
                        value,
                        visited,
                    );
                }
                if let Origin::Line(index) = origin {
                    return self.frame.is_some_and(|f| {
                        self.pure_tree(
                            module,
                            &f.lines()[*index].resolved,
                            value,
                            visited,
                        )
                    });
                }
                if let Origin::File(stem) = origin {
                    return self.cache.files.borrow().get(stem).is_some_and(
                        |c| self.pure_tree(module, &c.resolved, value, visited),
                    );
                }
                // A supplied written value is a host constant.
                true
            }
            Target::Constructor { origin, ty, .. } => {
                self.pure_constructor(origin, ty, visited)
            }
            Target::Members { head, members } => {
                self.pure_target(Some(head), visited)
                    && members
                        .iter()
                        .all(|member| self.pure_member(member, visited))
            }
            Target::TypeMember { ty, member } => {
                let owner = if let Target::Type { origin, name } = &**ty {
                    Some(crate::types::TypeName {
                        origin: origin.clone(),
                        name: name.clone(),
                    })
                } else {
                    None
                };
                self.pure_member_of(member, owner.as_ref(), visited)
            }
            _ => true,
        }
    }

    fn pure_constructor(
        &self,
        origin: &Origin,
        ty: &str,
        visited: &mut Vec<Target>,
    ) -> bool {
        let mut modules =
            core::iter::once((self.module, Origin::This))
                .chain(self.frame.into_iter().flat_map(|f| {
                    f.accepted
                        .modules()
                        .iter()
                        .enumerate()
                        .map(|(i, module)| (module, Origin::Line(i)))
                }))
                .chain(self.files.iter().map(|(name, module)| {
                    (module, Origin::File(name.clone()))
                }));
        modules.all(|(module, home)| {
            let arms: Vec<_> = module
                .entries
                .iter()
                .filter_map(|entry| {
                    let Entry::Item(item) = entry else {
                        return None;
                    };
                    let ItemKind::Impl {
                        target, members, ..
                    } = &item.kind
                    else {
                        return None;
                    };
                    self.type_name(module, &home, *target)
                        .is_some_and(|name| {
                            name.origin == *origin && name.name == ty
                        })
                        .then_some(members)
                })
                .flatten()
                .filter_map(|member| match member {
                    ImplMember::Constructor { arm, .. } => Some(arm),
                    ImplMember::Named { .. } => None,
                })
                .collect();
            if arms.is_empty() {
                return true;
            }
            let mut pure = |resolved| {
                arms.iter().all(|arm| {
                    self.pure_region(
                        module, resolved, arm.span, arm.body, visited,
                    )
                })
            };
            match &home {
                Origin::This => pure(self.resolved),
                Origin::Line(index) => self
                    .frame
                    .is_some_and(|frame| pure(&frame.lines()[*index].resolved)),
                Origin::File(stem) => self
                    .cache
                    .files
                    .borrow()
                    .get(stem)
                    .is_some_and(|file| pure(&file.resolved)),
                _ => false,
            }
        })
    }

    pub(super) fn pure_member(
        &self,
        name: &str,
        visited: &mut Vec<Target>,
    ) -> bool {
        self.pure_member_of(name, None, visited)
    }
    pub(super) fn pure_member_of(
        &self,
        name: &str,
        owner: Option<&crate::types::TypeName>,
        visited: &mut Vec<Target>,
    ) -> bool {
        if owner.is_none_or(|n| n.origin == Origin::Prelude)
            && matches!(name, "sin" | "cos" | "atan2" | "hypot")
        {
            return false;
        }
        if owner.is_some_and(|owner| owner.origin == Origin::Prelude)
            && matches!(name, "literal" | "sequence")
        {
            return true;
        }
        let key = Target::Value {
            origin: owner.map_or(Origin::This, |n| n.origin.clone()),
            name: format!(
                "@member:{}:{name}",
                owner.map_or("*", |n| n.name.as_str())
            ),
        };
        if visited.contains(&key) {
            self.purity_cycles.set(self.purity_cycles.get() + 1);
            return true;
        }
        if let Some(pure) = self.purity.borrow().get(&key) {
            return *pure;
        }
        let cycles = self.purity_cycles.get();
        visited.push(key.clone());
        let pure = self.pure_member_uncached(name, owner, visited);
        if !pure || self.purity_cycles.get() == cycles {
            self.purity.borrow_mut().insert(key, pure);
        }
        pure
    }

    fn can_derive_member(
        &self,
        name: &str,
        owner: Option<&crate::types::TypeName>,
    ) -> bool {
        matches!(name, "eq" | "cmp" | "show" | "default")
            && matches!(
                owner.and_then(|owner| {
                    let index = self.declarations_by_name().get(owner)?;
                    self.owner(&owner.origin)?.entries.get(*index)
                }),
                Some(Entry::Item(crate::ast::Item {
                    kind: ItemKind::Type {
                        members: Some(_),
                        ..
                    },
                    ..
                }))
            )
    }

    /// Whether every written `name` member of `owner` (of any type when
    /// `None`) is pure; only accepted lines that write an `impl` are
    /// read.
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn pure_member_uncached(
        &self,
        name: &str,
        owner: Option<&crate::types::TypeName>,
        visited: &mut Vec<Target>,
    ) -> bool {
        // The Prelude container rows are bodiless and enter the element's
        // written row, so they are as pure as that row.
        if owner.is_some_and(|owner| {
            owner.origin == Origin::Prelude
                && matches!(owner.name.as_str(), "Vec" | "Deque")
        }) && matches!(name, "show" | "eq" | "cmp")
        {
            return self.pure_member(name, visited);
        }
        let may_derive = self.can_derive_member(name, owner);
        let mut written = false;
        let modules = core::iter::once((self.module, Origin::This))
            .chain(self.frame.into_iter().flat_map(|f| {
                f.lines()
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.bindings.impls)
                    .map(move |(i, _)| (&f.accepted.modules()[i], Line(i)))
            }))
            .chain(self.files.iter().map(|(n, m)| (m, Origin::File(n.clone()))))
            .chain(
                self.declarations
                    .commands
                    .iter()
                    .map(|m| (&m.module, Origin::Commands)),
            )
            .chain(
                self.declarations
                    .modules
                    .iter()
                    .map(|m| (&m.module, Origin::Host(m.name.clone()))),
            );
        let prelude = owner
            .filter(|n| may_derive && n.origin == Origin::Prelude)
            .map(|_| (&self.declarations.prelude.module, Origin::Prelude));
        for (module, origin) in modules.chain(prelude) {
            for entry in &module.entries {
                let Entry::Item(item) = entry else {
                    continue;
                };
                let ItemKind::Impl {
                    target, members, ..
                } = &item.kind
                else {
                    continue;
                };
                if owner.is_some_and(|owner| {
                    self.type_name(module, &origin, *target).as_ref()
                        != Some(owner)
                }) {
                    continue;
                }
                for member in members {
                    if let ImplMember::Named { name: n, value, .. } = member {
                        if n.segments.last().is_none_or(|n| n != name) {
                            continue;
                        }
                        written = true;
                        if origin == Origin::Prelude {
                            continue;
                        }
                        let Some(value) = value else {
                            return false;
                        };
                        if matches!(origin, Origin::Host(_) | Origin::Commands)
                            && self.supplied_body_purity(
                                self.typed, &origin, *value,
                            ) == Some(false)
                        {
                            return false;
                        }
                        if let Origin::File(stem) = &origin {
                            if self.cache.files.borrow().get(stem).is_some_and(
                                |c| {
                                    !self.pure_tree(
                                        module,
                                        &c.resolved,
                                        *value,
                                        visited,
                                    )
                                },
                            ) {
                                return false;
                            }
                        }
                        let resolved = match &origin {
                            Origin::This => Some(self.resolved),
                            Origin::Line(i) => {
                                self.frame.map(|f| &f.lines()[*i].resolved)
                            }
                            _ => None,
                        };
                        if resolved.is_some_and(|r| {
                            !self.pure_tree(module, r, *value, visited)
                        }) {
                            return false;
                        }
                    }
                }
            }
        }
        // A derived operation may enter a written row on any nested value.
        !may_derive || written || self.pure_member(name, visited)
    }
}
