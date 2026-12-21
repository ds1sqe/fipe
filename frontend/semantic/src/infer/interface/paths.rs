//! Export paths: a module name, a dot, then a member name or `Type.member`.
use super::{members::Local, sources::Sources};
use crate::{
    decl::Declarations,
    resolve::{
        exported, public_impl_member, sources::SourceContext, Origin, Target,
    },
};
use alloc::{string::String, vec::Vec};
use fipe_base::artifact::SourceOrigin;

/// The member a well formed export path names, followed through public
/// `use` items to where it is declared. `None` for a path that names no
/// public member of a library source, host module or `commands`.
pub(super) fn resolve(
    sources: &Sources<'_>,
    declarations: &Declarations,
    context: SourceContext<'_>,
    path: &str,
) -> Option<(Origin, Local)> {
    if path.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let segments: Vec<&str> = path.split('.').collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    let (module, rest) = (1..segments.len()).rev().find_map(|at| {
        let module = segments[..at].join(".");
        let source = sources.all().iter().find(|source| {
            source.name == module && source.tag != SourceOrigin::Prelude
        })?;
        Some((source.origin.clone(), &segments[at..]))
    })?;
    match rest {
        [name] => value_or_type(declarations, context, &module, name),
        [owner, member] => {
            let Target::Type { origin, name } =
                exported(declarations, context, &module, owner, true)?
            else {
                return None;
            };
            let found = sources.get(&origin)?.module?;
            public_impl_member(found, &name, member).then(|| {
                (
                    origin,
                    Local::Method {
                        ty: name,
                        name: String::from(*member),
                    },
                )
            })
        }
        _ => None,
    }
}

/// A type wins over a value of the same name.
fn value_or_type(
    declarations: &Declarations,
    context: SourceContext<'_>,
    module: &Origin,
    name: &str,
) -> Option<(Origin, Local)> {
    let target = exported(declarations, context, module, name, true)
        .or_else(|| exported(declarations, context, module, name, false))?;
    match target {
        Target::Type { origin, name } => Some((origin, Local::Type(name))),
        Target::Value { origin, name } => Some((origin, Local::Value(name))),
        Target::Constructor { origin, ty, name } => {
            Some((origin, Local::Constructor { ty, name }))
        }
        _ => None,
    }
}
