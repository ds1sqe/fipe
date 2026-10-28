use super::{signature, Error, Kind, Reason};
use crate::{
    ast::{Entry, ImplMember, ItemKind, Module, TypeId},
    token::Span,
};
use alloc::{string::String, vec::Vec};

pub(super) fn check(module: &Module, errors: &mut Vec<Error>) {
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { name, ty } => {
                spots(module, item.doc.as_deref(), *ty, name.span, errors);
            }
            ItemKind::Impl { members, .. } => {
                for member in members {
                    if let ImplMember::Named {
                        doc,
                        name,
                        annotation: Some(ty),
                        value: None,
                        ..
                    } = member
                    {
                        spots(module, doc.as_deref(), *ty, name.span, errors);
                    }
                }
            }
            ItemKind::Type { .. } | ItemKind::Use { .. } => {}
        }
    }
}

fn spots(
    module: &Module,
    doc: Option<&str>,
    ty: TypeId,
    span: Span,
    errors: &mut Vec<Error>,
) {
    let Some(doc) = doc else { return };
    let kind = signature(module, ty);
    for entry in crate::documentation::parse(doc).entries {
        let crate::documentation::Kind::Parameter(name) = entry.kind else {
            continue;
        };
        let exists = matches!(&kind, Kind::Function { spots, .. }
            if spots.iter().any(|spot| spot.name.as_deref() == Some(name)));
        if !exists {
            errors.push(Error {
                span,
                reason: Reason::UnknownDocSpot {
                    name: String::from(name),
                },
            });
        }
    }
}
