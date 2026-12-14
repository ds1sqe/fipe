//! Cards and signatures for a source's public declarations and members.
use super::{exports::canonical, hex, Card, Source};
use fipe_ast::ast::{
    Entry, ExprId, ExprKind, Field, ImplMember, Item, ItemKind, Member, Module,
    Name, PatternId, PatternKind, TypeId, TypeParameter,
};
use fipe_base::token::Span;
use fipe_semantic::resolve::{Export, Target};
use std::collections::BTreeSet;

const fn kind(target: &Target) -> &'static str {
    match target {
        Target::Type { .. } => "type",
        Target::Constructor { .. } => "constructor",
        Target::Module(_) => "module",
        _ => "value",
    }
}

pub(super) fn cards(source: &Source, exports: &[Export]) -> Vec<Card> {
    let mut cards = Vec::new();
    let mut seen = BTreeSet::new();
    for export in exports {
        let target = canonical(&export.target, &source.home);
        // Nominal tests can export the same identity in both resolver namespaces.
        if !seen.insert((export.name.clone(), target.clone(), export.span)) {
            continue;
        }
        let alias_owner = source.module.entries.iter().find_map(|entry| {
            let Entry::Item(item) = entry else {
                return None;
            };
            let ItemKind::Use { names } = &item.kind else {
                return None;
            };
            names
                .iter()
                .any(|name| name.binding_span() == export.span)
                .then_some(item.span)
        });
        let mut anchor = format!("{}-{}", kind(&target), hex(&export.name));
        if let Target::Constructor { ty, .. } = &target {
            anchor.push('-');
            anchor.push_str(&hex(ty));
        }
        let (owner, signature) = alias_owner.map_or_else(
            || signature(source, export),
            |owner| {
                anchor = format!("alias-{anchor}");
                (Some(owner), export.name.clone())
            },
        );
        cards.push(Card {
            name: export.name.clone(),
            kind: kind(&target),
            anchor,
            target: alias_owner.is_none().then_some(target.clone()),
            site: export.span,
            owner,
            signature,
            alias: alias_owner.map(|_| target),
        });
    }
    let exported_types: BTreeSet<_> = cards
        .iter()
        .filter_map(|card| match &card.target {
            Some(target @ Target::Type { .. }) => Some(target.clone()),
            _ => None,
        })
        .collect();
    for entry in &source.module.entries {
        let Entry::Item(item) = entry else {
            continue;
        };
        match &item.kind {
            ItemKind::Type { name, members, .. } => {
                let ty = Target::Type {
                    origin: source.home.clone(),
                    name: name.segments.join("."),
                };
                if exported_types.contains(&ty) {
                    type_fields(
                        source,
                        name,
                        members.as_deref().unwrap_or_default(),
                        &ty,
                        &mut cards,
                    );
                }
            }
            ItemKind::Impl {
                target,
                claim,
                members,
            } => {
                let Some(ty) = source
                    .resolved
                    .ty(*target)
                    .map(|ty| canonical(ty, &source.home))
                else {
                    continue;
                };
                if exported_types.contains(&ty) {
                    implementation_card(
                        source, item, *target, *claim, members, &ty, &mut cards,
                    );
                    member_cards(source, &ty, members, &mut cards);
                }
            }
            _ => {}
        }
    }
    cards
}

fn type_fields(
    source: &Source,
    name: &Name,
    members: &[Member],
    ty: &Target,
    cards: &mut Vec<Card>,
) {
    let owner = name.segments.join(".");
    for member in members {
        match member {
            Member::Field(field) => {
                field_card(source, ty, &owner, field, cards);
            }
            Member::Constructor { name, fields, .. } => {
                let constructor = name.segments.join(".");
                let target = Target::Constructor {
                    origin: source.home.clone(),
                    ty: owner.clone(),
                    name: constructor.clone(),
                };
                if cards
                    .iter()
                    .any(|card| card.target.as_ref() == Some(&target))
                {
                    for field in fields {
                        field_card(
                            source,
                            &target,
                            &format!("{owner}.{constructor}"),
                            field,
                            cards,
                        );
                    }
                }
            }
        }
    }
}

fn implementation_card(
    source: &Source,
    item: &Item,
    target: TypeId,
    claim: Option<TypeId>,
    members: &[ImplMember],
    ty: &Target,
    cards: &mut Vec<Card>,
) {
    if item.doc.is_none()
        || !members.iter().any(|member| {
            matches!(member, ImplMember::Named { public: true, .. })
        })
    {
        return;
    }
    let Target::Type { name: owner, .. } = ty else {
        return;
    };
    let stem = format!("implementation-{}", hex(owner));
    let count = cards
        .iter()
        .filter(|card| card.kind == "implementation" && card.name == *owner)
        .count();
    let anchor = if count == 0 {
        stem
    } else {
        format!("{stem}-{count}")
    };
    let node = source.module.ty(target).expect("resolved impl target");
    let mut signature =
        format!("impl {}", &source.text[node.span.start..node.span.end]);
    if let Some(node) = claim.and_then(|id| source.module.ty(id)) {
        signature.push_str(": ");
        signature.push_str(&source.text[node.span.start..node.span.end]);
    }
    cards.push(Card {
        name: owner.clone(),
        kind: "implementation",
        anchor,
        target: None,
        site: node.span,
        owner: Some(item.span),
        signature,
        alias: None,
    });
}

fn member_cards(
    source: &Source,
    ty: &Target,
    members: &[ImplMember],
    cards: &mut Vec<Card>,
) {
    let Target::Type { name: owner, .. } = ty else {
        return;
    };
    for member in members {
        if let ImplMember::Named {
            public: true,
            name,
            annotation,
            span,
            ..
        } = member
        {
            let member = name.segments.join(".");
            let stem = format!("member-{}-{}", hex(owner), hex(&member));
            let duplicates = cards
                .iter()
                .filter(|card| {
                    card.anchor == stem
                        || card.anchor.starts_with(&format!("{stem}-"))
                })
                .count();
            let anchor = if duplicates == 0 {
                stem
            } else {
                format!("{stem}-{duplicates}")
            };
            cards.push(Card {
                name: format!("{owner}.{member}"),
                kind: "member",
                anchor,
                target: Some(Target::TypeMember {
                    ty: Box::new(ty.clone()),
                    member: member.clone(),
                }),
                site: name.span,
                owner: Some(*span),
                signature: annotated(source, &member, *annotation),
                alias: None,
            });
        }
    }
}

fn field_card(
    source: &Source,
    target: &Target,
    owner: &str,
    field: &Field,
    cards: &mut Vec<Card>,
) {
    if !field.public {
        return;
    }
    let name = field.name.segments.join(".");
    cards.push(Card {
        name: format!("{owner}.{name}"),
        kind: "field",
        anchor: format!("field-{}-{}", hex(owner), hex(&name)),
        target: Some(Target::TypeMember {
            ty: Box::new(target.clone()),
            member: name.clone(),
        }),
        site: field.name.span,
        owner: Some(field.span),
        signature: annotated(source, &name, Some(field.ty)),
        alias: None,
    });
}

fn annotated(
    source: &Source,
    name: &str,
    annotation: Option<TypeId>,
) -> String {
    annotation.and_then(|id| source.module.ty(id)).map_or_else(
        || name.into(),
        |ty| format!("{name}: {}", &source.text[ty.span.start..ty.span.end]),
    )
}

pub(super) fn binder_site(
    module: &Module,
    mut pattern: PatternId,
) -> Option<Span> {
    loop {
        match &module.pattern(pattern)?.kind {
            PatternKind::Name(name) | PatternKind::Default { name, .. } => {
                return Some(name.span)
            }
            PatternKind::Group(inner) => pattern = *inner,
            _ => return None,
        }
    }
}

fn signature(source: &Source, export: &Export) -> (Option<Span>, String) {
    for entry in &source.module.entries {
        let signature = match entry {
            Entry::Line(id) => binding_signature(source, export, *id),
            Entry::Item(item) => item_signature(source, export, item),
        };
        if let Some(signature) = signature {
            return signature;
        }
    }
    (None, export.name.clone())
}

/// Use a binding's annotation only when its binder names this export.
fn binding_signature(
    source: &Source,
    export: &Export,
    id: ExprId,
) -> Option<(Option<Span>, String)> {
    let expr = source.module.expr(id)?;
    let ExprKind::Bind {
        pattern,
        annotation,
        ..
    } = &expr.kind
    else {
        return None;
    };
    if !source
        .module
        .pattern(*pattern)
        .is_some_and(|pattern| contains(pattern.span, export.span))
    {
        return None;
    }
    Some((
        Some(expr.span),
        annotated(
            source,
            &export.name,
            annotation.filter(|_| {
                binder_site(&source.module, *pattern) == Some(export.span)
            }),
        ),
    ))
}

/// Match a declared value, a type or its constructor by the exported name's span.
fn item_signature(
    source: &Source,
    export: &Export,
    item: &Item,
) -> Option<(Option<Span>, String)> {
    match &item.kind {
        ItemKind::Declare { name, ty } if name.span == export.span => {
            Some((Some(item.span), annotated(source, &export.name, Some(*ty))))
        }
        ItemKind::Type {
            name,
            parameters,
            base,
            resource,
            ..
        } if name.span == export.span => {
            if matches!(export.target, Target::Constructor { .. }) {
                // A public constructor identity does not promise foreign construction.
                return Some((
                    None,
                    format!(
                        "{} (construction follows field privacy)",
                        export.name
                    ),
                ));
            }
            Some((
                Some(item.span),
                type_header(source, &export.name, *resource, parameters, *base),
            ))
        }
        ItemKind::Type { members, .. } => {
            member_signature(export, members.as_deref().unwrap_or_default())
        }
        _ => None,
    }
}

/// Find the member constructor whose name has the exported span.
fn member_signature(
    export: &Export,
    members: &[Member],
) -> Option<(Option<Span>, String)> {
    for member in members {
        if let Member::Constructor { name, span, .. } = member {
            if name.span == export.span {
                return Some((
                    Some(*span),
                    format!(
                        "{} (construction follows field privacy)",
                        export.name
                    ),
                ));
            }
        }
    }
    None
}

fn type_header(
    source: &Source,
    name: &str,
    resource: bool,
    parameters: &[TypeParameter],
    base: Option<TypeId>,
) -> String {
    let mut text =
        format!("type {}{}", if resource { "resource " } else { "" }, name);
    if !parameters.is_empty() {
        text.push('<');
        for (index, parameter) in parameters.iter().enumerate() {
            if index > 0 {
                text.push_str(", ");
            }
            text.push_str(&parameter.name.segments.join("."));
            if let Some(bound) =
                parameter.bound.and_then(|id| source.module.ty(id))
            {
                text.push_str(": ");
                text.push_str(&source.text[bound.span.start..bound.span.end]);
            }
            if let Some(default) =
                parameter.default.and_then(|id| source.module.ty(id))
            {
                text.push_str(" = ");
                text.push_str(
                    &source.text[default.span.start..default.span.end],
                );
            }
        }
        text.push('>');
    }
    if let Some(base) = base.and_then(|id| source.module.ty(id)) {
        text.push_str(": ");
        text.push_str(&source.text[base.span.start..base.span.end]);
    }

    text
}

const fn contains(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}
