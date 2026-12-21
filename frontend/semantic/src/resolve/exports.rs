//! A module's public names as another source sees them, including names it
//! re-exports with `pub use`, for the interface writer.
use super::{
    last, named,
    targets::{namespace_type, namespace_value},
    Origin, Resolver, Space, Target,
};
use crate::{
    ast::{Entry, ImplMember, ItemKind, Module},
    decl::Declarations,
    resolve::sources::SourceContext,
};

/// The member a public `name` of `origin` stands for, in the type namespace
/// when `ty` and in the value namespace otherwise. Aliases are followed to
/// the original member. A private name, an unknown one and a name of the
/// prelude give `None`.
pub fn exported(
    declarations: &Declarations,
    context: SourceContext<'_>,
    origin: &Origin,
    name: &str,
    ty: bool,
) -> Option<Target> {
    let space = if ty { Space::Type } else { Space::Value };
    if *origin == Origin::Commands {
        let namespace = declarations.commands.as_ref()?;
        return if ty {
            namespace
                .ty(name)
                .filter(|declared| declared.public)
                .and_then(|_| namespace_type(namespace, origin.clone(), name))
        } else {
            namespace_value(namespace, origin.clone(), name)
                .filter(|_| namespace.value(name).is_none_or(|d| d.public))
        };
    }
    let empty = Module::default();
    let mut resolver = Resolver::new(&empty, declarations, context.files);
    resolver.sources = context;
    resolver.exported(origin, name, space)
}

/// Whether `module` has a public member `member` in an impl of the type
/// `owner`. Members of an impl with a claim are public.
pub fn public_impl_member(module: &Module, owner: &str, member: &str) -> bool {
    module.entries.iter().any(|entry| {
        let Entry::Item(item) = entry else {
            return false;
        };
        let ItemKind::Impl {
            target,
            claim,
            members,
        } = &item.kind
        else {
            return false;
        };
        named(module, *target).is_some_and(|name| name == owner)
            && members.iter().any(|candidate| {
                matches!(candidate, ImplMember::Named { name, public, .. }
                    if last(name) == member && (*public || claim.is_some()))
            })
    })
}
