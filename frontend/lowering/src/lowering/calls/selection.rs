//! Selection: the operation a selected callee lowers to, with the
//! declarations and arities a selection reads.
use super::super::{
    hir, home_origin, owner, Index, Origin, Source, String, Type, Vec,
};
use crate::typed::contract::host::IndexedTarget;

impl Index {
    pub(in super::super) fn selected(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        selected: &crate::typed::Selected,
        arguments: &[Type],
        ty: &Type,
        receiver: Option<usize>,
    ) -> usize {
        let (kind, evidence) =
            self.selected_kind(source, selected, arguments, ty, receiver);
        self.instantiated_node(source, span, ty, kind, evidence)
    }

    /// The operation a selection lowers to, for the node that holds it.
    pub(in super::super) fn selected_kind(
        &mut self,
        source: &Source<'_>,
        selected: &crate::typed::Selected,
        arguments: &[Type],
        ty: &Type,
        receiver: Option<usize>,
    ) -> (hir::Kind, Option<super::super::InstantiationEvidence>) {
        use crate::typed::Selected;
        match selected {
            Selected::Value { origin, site } => {
                self.selected_value(source, origin, *site, arguments)
            }
            Selected::Declared { origin, site } => {
                (self.selected_declaration(source, origin, *site, ty), None)
            }
            Selected::Derived { ty, kind } => (
                hir::Kind::Derived {
                    kind: *kind,
                    ty: self.source_ty(source, ty),
                },
                None,
            ),
            Selected::Constructor { ty, name } => {
                (self.selected_constructor(source, ty, name), None)
            }
            Selected::Field { index, .. } => (
                hir::Kind::Field {
                    value: receiver.expect("field has a receiver"),
                    index: *index,
                },
                None,
            ),
            Selected::Member { name, .. } => (
                hir::Kind::Dispatch {
                    receiver: hir::Receiver::Value(
                        receiver.expect("member has a receiver"),
                    ),
                    member: self.dispatch[&(name.clone(), false)],
                },
                None,
            ),
            Selected::Static { head, name } => (
                hir::Kind::Dispatch {
                    receiver: hir::Receiver::Meaning(
                        self.source_ty(source, head),
                    ),
                    member: self.dispatch[&(name.clone(), true)],
                },
                None,
            ),
        }
    }

    /// Capture a selected definition and lower its hidden meanings
    /// and instantiation evidence.
    fn selected_value(
        &mut self,
        source: &Source<'_>,
        origin: &Origin,
        site: crate::token::Span,
        arguments: &[Type],
    ) -> (hir::Kind, Option<super::super::InstantiationEvidence>) {
        let origin = home_origin(&source.home, origin);
        let index = self.definitions[&(origin.clone(), site)];
        self.store.capture_host_target(IndexedTarget {
            origin,
            site,
            target: hir::Implementation::Definition {
                index,
                meanings: Vec::new(),
            },
        });
        let count = self.store.tables().definitions[index].hidden.len();
        let meanings = (0..count)
            .map(|position| {
                let position = {
                    let tables = self.store.tables();
                    let definition = &tables.definitions[index];
                    let hidden = definition.hidden[position];
                    definition
                        .parameters
                        .iter()
                        .position(|parameter| *parameter == hidden)
                        .expect("hidden parameter belongs to definition")
                };
                self.source_ty(source, &arguments[position])
            })
            .collect();
        let evidence = self.instantiation(
            source,
            hir::InstantiationTarget::Definition(index),
            arguments,
        );
        (hir::Kind::Definition { index, meanings }, evidence)
    }

    /// Intern a declaration on first use and capture
    /// its host target on every selection.
    fn selected_declaration(
        &mut self,
        source: &Source<'_>,
        origin: &Origin,
        site: crate::token::Span,
        ty: &Type,
    ) -> hir::Kind {
        let origin = home_origin(&source.home, origin);
        let key = (origin.clone(), site);
        let index = if let Some(index) = self.declarations.get(&key) {
            *index
        } else {
            let (ordinal, label) = declaration(source, &origin, site);
            let namespace = self.namespace(&origin);
            let reply = self.reply_entry(source, &origin, site, ty, namespace);
            let ty = self.source_ty(source, ty);
            let index = self.store.push_declaration(hir::Declaration {
                namespace,
                index: ordinal,
                label,
                ty,
                reply,
            });
            self.declarations.insert(key, index);
            index
        };
        self.store.capture_host_target(IndexedTarget {
            origin,
            site,
            target: hir::Implementation::Declared(index),
        });
        hir::Kind::Declared(index)
    }

    /// Resolve a constructor and its fields from the nominal result type.
    fn selected_constructor(
        &mut self,
        source: &Source<'_>,
        ty: &Type,
        name: &str,
    ) -> hir::Kind {
        let mut result = ty;
        while let Type::Function { result: next, .. } = result {
            result = next;
        }
        let hir::Type::Meaning { index: meaning, .. } =
            self.source_ty(source, result)
        else {
            unreachable!("constructor result is nominal")
        };
        let constructor = self.constructor_index(meaning, name);
        let count = self.store.tables().meanings[meaning].constructors
            [constructor]
            .fields
            .len();
        hir::Kind::Constructor {
            meaning,
            constructor,
            fields: (0..count).collect(),
        }
    }

    /// The entry each reply of a host declaration passes: its declared
    /// result's own limit. A prelude native has none, and neither has a
    /// generic declaration, whose one row serves every instantiation.
    fn reply_entry(
        &mut self,
        source: &Source<'_>,
        origin: &Origin,
        site: crate::token::Span,
        ty: &Type,
        namespace: usize,
    ) -> Option<usize> {
        if *origin == Origin::Prelude {
            return None;
        }
        let contract = &source
            .typed
            .host_uses
            .values()
            .find(|usage| {
                let member = &usage.source.member;
                member.declaration == site
                    && home_origin(&source.home, &member.origin) == *origin
            })?
            .source;
        if !contract.scheme.variables.is_empty() {
            return None;
        }
        let mut result = ty;
        for _ in 0..declaration_arity(source, origin, site) {
            let Type::Function { result: next, .. } = result else {
                return None;
            };
            result = next;
        }
        self.limit_entry(source, result, (site, namespace), false)
    }
}

// Primitive ordinals follow source order, independent of use order.
fn declaration(
    source: &Source<'_>,
    origin: &Origin,
    site: crate::token::Span,
) -> (usize, String) {
    let module = owner(source.declarations, source.files, origin);
    let (index, name) = super::super::declaration_names(module)
        .enumerate()
        .find(|(_, name)| name.span == site)
        .expect("primitive declaration");
    (index, name.segments.join("."))
}

/// Count the original annotation's arrows before substituting its result.
pub(super) fn declaration_arity(
    source: &Source<'_>,
    origin: &Origin,
    site: crate::token::Span,
) -> usize {
    use crate::ast::{Entry, ImplMember, ItemKind, TypeKind};
    let module = owner(source.declarations, source.files, origin);
    let mut found = None;
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { name, ty } if name.span == site => {
                found = Some(*ty);
            }
            ItemKind::Impl { members, .. } => {
                for member in members {
                    let ImplMember::Named {
                        name,
                        annotation: Some(ty),
                        value: None,
                        ..
                    } = member
                    else {
                        continue;
                    };
                    if name.span == site {
                        found = Some(*ty);
                    }
                }
            }
            _ => (),
        }
    }
    let mut ty = found.expect("original declaration annotation");
    if let Some(TypeKind::Qualified { ty: inner, .. }) =
        module.ty(ty).map(|ty| &ty.kind)
    {
        ty = *inner;
    }
    let mut arity = 0;
    while let Some(TypeKind::Function { result, .. }) =
        module.ty(ty).map(|ty| &ty.kind)
    {
        arity += 1;
        ty = *result;
    }
    arity
}
