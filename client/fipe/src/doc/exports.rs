//! Public exports of supplied modules and the origins of resolved targets.
use fipe_ast::ast::{Entry, ItemKind, Member, Module};
use fipe_base::token::Span;
use fipe_semantic::{
    decl::{Declared, Kind, Namespace},
    resolve::{Export, Origin, Target},
};
use std::collections::BTreeSet;

pub(super) fn declared_exports(
    namespace: &Namespace,
    home: &Origin,
) -> Vec<Export> {
    let mut exports = Vec::new();
    for ty in &namespace.types {
        if ty.public {
            exports.push(Export {
                name: ty.name.clone(),
                span: ty.span,
                target: Target::Type {
                    origin: home.clone(),
                    name: ty.name.clone(),
                },
            });
        }
    }
    append_constructors(namespace, home, &mut exports);
    for value in namespace.values.iter().filter(|value| value.public) {
        exports.push(Export {
            name: value.name.clone(),
            span: value.span,
            target: Target::Value {
                origin: home.clone(),
                name: value.name.clone(),
            },
        });
    }
    exports
}

/// Append the constructors of public types that have a declaration site.
fn append_constructors(
    namespace: &Namespace,
    home: &Origin,
    exports: &mut Vec<Export>,
) {
    for ty in namespace.types.iter().filter(|ty| ty.public) {
        let Kind::Type { constructors, .. } = &ty.kind else {
            continue;
        };
        for constructor in constructors {
            if let Some(span) =
                constructor_site(&namespace.module, ty, constructor)
            {
                exports.push(Export {
                    name: constructor.clone(),
                    span,
                    target: Target::Constructor {
                        origin: home.clone(),
                        ty: ty.name.clone(),
                        name: constructor.clone(),
                    },
                });
            }
        }
    }
}

/// Find the constructor's name on the type itself or one of its members.
fn constructor_site(
    module: &Module,
    ty: &Declared,
    constructor: &str,
) -> Option<Span> {
    module.entries.iter().find_map(|entry| {
        let Entry::Item(item) = entry else {
            return None;
        };
        let ItemKind::Type { name, members, .. } = &item.kind else {
            return None;
        };
        if name.span != ty.span {
            return None;
        }
        if constructor == ty.name {
            return Some(name.span);
        }
        members.iter().flatten().find_map(|member| match member {
            Member::Constructor { name, .. }
                if name.segments.join(".") == *constructor =>
            {
                Some(name.span)
            }
            _ => None,
        })
    })
}

pub(super) fn target_homes(target: &Target, homes: &mut BTreeSet<Origin>) {
    match target {
        Target::Value { origin, .. }
        | Target::Type { origin, .. }
        | Target::Constructor { origin, .. }
        | Target::Module(origin) => {
            homes.insert(origin.clone());
        }
        Target::TypeMember { ty, .. } => target_homes(ty, homes),
        Target::Members { head, .. } => target_homes(head, homes),
        _ => {}
    }
}

pub(super) fn canonical(target: &Target, home: &Origin) -> Target {
    let origin = |origin: &Origin| {
        if *origin == Origin::This {
            home.clone()
        } else {
            origin.clone()
        }
    };
    match target {
        Target::Value { origin: from, name } => Target::Value {
            origin: origin(from),
            name: name.clone(),
        },
        Target::Type { origin: from, name } => Target::Type {
            origin: origin(from),
            name: name.clone(),
        },
        Target::Constructor {
            origin: from,
            ty,
            name,
        } => Target::Constructor {
            origin: origin(from),
            ty: ty.clone(),
            name: name.clone(),
        },
        Target::Module(from) => Target::Module(origin(from)),
        Target::TypeMember { ty, member } => Target::TypeMember {
            ty: Box::new(canonical(ty, home)),
            member: member.clone(),
        },
        Target::Members { head, members } => Target::Members {
            head: Box::new(canonical(head, home)),
            members: members.clone(),
        },
        other => other.clone(),
    }
}
