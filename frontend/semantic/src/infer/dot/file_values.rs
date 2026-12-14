//! Lookup and import of values and members from file modules.
use super::super::arms::heads_in;
use super::{Callee, Infer, Reason};
use crate::{
    ast::{Entry, ExprKind, ImplMember, Module, PatternKind},
    resolve::Origin,
    token::Span,
    typed::{binding::Local, Typed},
    types::{Scheme, Subst, Type},
};
use alloc::{string::String, vec::Vec};

impl<'a> Infer<'a> {
    /// A binding of a file module: that module typed on its own, its
    /// binding's type instantiated here.
    pub(in super::super) fn file_value(
        &mut self,
        stem: &str,
        name: &str,
        span: Span,
    ) -> Callee {
        let Some((module, typed)) = self.file_typed(stem, span) else {
            return Callee::plain(self.fresh());
        };
        if self.resolved.context_owner.as_deref() == Some(stem) {
            if let Some(callee) =
                self.file_local_value(stem, name, span, &typed)
            {
                return callee;
            }
        }
        let final_site = self.cached_file(stem).and_then(|checked| {
            checked
                .resolved
                .exports
                .iter()
                .find(|export| export.name == name)
                .map(|export| export.span)
        });
        // The module's final binding of the name is its export.
        let binding = module.entries.iter().rev().find_map(|entry| {
            let Entry::Line(id) = entry else { return None };
            let ExprKind::Bind { pattern, value, .. } =
                &module.expressions[id.0].kind
            else {
                return None;
            };
            match &module.patterns[pattern.0].kind {
                PatternKind::Name(n) if Some(n.span) == final_site => {
                    Some((*id, *value, n.span))
                }
                _ => None,
            }
        });
        let Some((id, value, site)) = binding else {
            return self
                .file_local_value(stem, name, span, &typed)
                .unwrap_or_else(|| Callee::plain(self.fresh()));
        };
        let Some(scheme) = typed.binding(id) else {
            return Callee::plain(self.fresh());
        };
        let (ty, meanings) = self.imported_meanings(scheme, stem, span);
        let heads = match &module.expressions[value.0].kind {
            ExprKind::Arms(arms) => Some(heads_in(module, arms)),
            _ => None,
        };
        let mut callee = self.with_heads(ty, heads.as_deref());
        callee.meanings = meanings;
        callee.selected = Some(crate::typed::Selected::Value {
            origin: Origin::File(String::from(stem)),
            site,
        });
        callee.home = Some(Origin::File(String::from(stem)));
        callee
    }

    fn file_local_value(
        &mut self,
        stem: &str,
        name: &str,
        span: Span,
        typed: &Typed,
    ) -> Option<Callee> {
        let checked = self.cached_file(stem)?;
        let definition = checked
            .resolved
            .definitions
            .iter()
            .rev()
            .find(|d| !d.ty && d.name == name)?;
        let crate::resolve::Target::Local { site } = definition.target else {
            return None;
        };
        let local = typed.frozen.iter().rev().find_map(|(at, local)| {
            (*at == (site.start, site.end)).then_some(local)
        })?;
        let (ty, meanings, owner) = self.imported_member(local, stem, span);
        let mut callee = self.with_heads(ty, local.heads.as_deref());
        callee.meanings = meanings;
        callee.owner = owner;
        callee.home = Some(Origin::File(String::from(stem)));
        callee.selected = Some(crate::typed::Selected::Value {
            origin: Origin::File(String::from(stem)),
            site,
        });
        Some(callee)
    }

    /// Whether `ty` is a file module's type with a non-`pub` inherent
    /// member `member`: [`Self::self_function`] found no function for
    /// `member`, so a caller reports this instead of [`Reason::NoField`].
    pub(super) fn hidden_member(&self, ty: &Type, member: &str) -> bool {
        let Type::Named { name: owner, .. } = ty else {
            return false;
        };
        let Origin::File(stem) = &owner.origin else {
            return false;
        };
        !self.private_owner(&owner.origin)
            && self.file_member_hidden(stem, &owner.name, member)
    }

    /// Whether file module `stem`'s inherent impl of `ty` names `member`
    /// without `pub`.
    fn file_member_hidden(&self, stem: &str, ty: &str, member: &str) -> bool {
        let origin = Origin::File(String::from(stem));
        let Some(module) = self.owner(&origin) else {
            return false;
        };
        super::lower::impls(module, ty).flatten().any(|m| {
            matches!(
                m,
                ImplMember::Named { public: false, name, .. }
                    if super::last(name) == member && !module.claim_member(name.span)
            )
        })
    }

    /// The `pub` inherent member `member` of type `ty` declared in file
    /// module `stem`, typed there and instantiated here.
    pub(super) fn file_member(
        &mut self,
        stem: &str,
        ty: &str,
        member: &str,
        span: Span,
    ) -> Option<Callee> {
        let origin = Origin::File(String::from(stem));
        let module = self.owner(&origin)?;
        let site =
            super::lower::impls(module, ty).flatten().find_map(
                |m| match m {
                    ImplMember::Named { public, name, .. }
                        if (*public
                            || module.claim_member(name.span)
                            || self.private_owner(&origin))
                            && super::last(name) == member =>
                    {
                        Some(name.span)
                    }
                    _ => None,
                },
            )?;
        let Some((_, typed)) = self.file_typed(stem, span) else {
            return Some(Callee::plain(self.fresh()));
        };
        let local = typed
            .frozen
            .iter()
            .rev()
            .find(|(key, _)| *key == (site.start, site.end))
            .map(|(_, local)| local.clone());
        let Some(local) = local else {
            return Some(Callee::plain(self.fresh()));
        };
        let (ty, meanings, owner) = self.imported_member(&local, stem, span);
        let mut callee = self.with_heads(ty, local.heads.as_deref());
        callee.meanings = meanings;
        callee.owner = owner;
        callee.home = Some(origin.clone());
        callee.selected = Some(crate::typed::Selected::Value { origin, site });
        Some(callee)
    }

    /// File module `stem` typed on its own for a use at `span`; `None`
    /// when the use closes an import cycle, which is reported here.
    pub(super) fn file_typed(
        &mut self,
        stem: &str,
        span: Span,
    ) -> Option<(&'a Module, alloc::rc::Rc<Typed>)> {
        let origin = Origin::File(String::from(stem));
        let module = self.owner(&origin)?;
        if self.visiting.iter().any(|s| s == stem) {
            self.error(span, Reason::ImportCycle);
            return None;
        }
        let checked = super::files::check_file(
            stem,
            self.declarations,
            self.files,
            self.file_cache,
            &self.visiting,
        )?;
        if checked
            .type_errors
            .iter()
            .any(|e| e.reason == Reason::ImportCycle)
        {
            self.error(span, Reason::ImportCycle);
            return None;
        }
        Some((module, checked.typed))
    }

    /// A scheme typed in file module `stem`, instantiated here: its
    /// variables are another substitution's, so all are quantified, and
    /// the module's own declarations are named by the module.
    pub(super) fn imported_member(
        &mut self,
        local: &Local,
        stem: &str,
        span: Span,
    ) -> (Type, Vec<Type>, Option<Type>) {
        self.imported_declared_member(
            local,
            &Origin::File(String::from(stem)),
            span,
        )
    }

    pub(super) fn imported_declared_member(
        &mut self,
        local: &Local,
        origin: &Origin,
        span: Span,
    ) -> (Type, Vec<Type>, Option<Type>) {
        let mut scheme = local.scheme.rehome(origin);
        let owner = local.owner.as_ref().map(|owner| owner.rehome(origin));
        let root = owner.as_ref().map_or_else(
            || scheme.ty.clone(),
            |owner| Type::Tuple(alloc::vec![scheme.ty.clone(), owner.clone()]),
        );
        let general = Scheme::generalize(
            &root,
            &scheme.obligations,
            &[],
            &Subst::default(),
        );
        let mut variables = if owner.is_some() {
            scheme.variables.clone()
        } else {
            Vec::new()
        };
        for var in general.variables {
            if !variables.contains(&var) {
                variables.push(var);
            }
        }
        for (ty, _, _) in &scheme.literals {
            ty.variables(&mut variables);
        }
        scheme.variables = variables;
        self.instantiate_member(&scheme, owner.as_ref(), span)
    }

    fn imported_meanings(
        &mut self,
        scheme: &Scheme,
        stem: &str,
        span: Span,
    ) -> (Type, Vec<Type>) {
        let mut imported = scheme.rehome(&Origin::File(String::from(stem)));
        imported.variables = Scheme::generalize(
            &imported.ty,
            &imported.obligations,
            &[],
            &Subst::default(),
        )
        .variables;
        self.instantiate_with_meanings(&imported, span)
    }
}
