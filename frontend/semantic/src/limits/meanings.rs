use crate::types::{Type, Var};
use alloc::{boxed::Box, string::String};

#[must_use]
pub fn meaning(ty: &Type) -> &Type {
    match ty {
        Type::Limited { meaning, .. } => meaning,
        _ => ty,
    }
}

/// Give a declaration's own stored facts the same canonical binders as its scheme.
#[must_use]
pub fn canonical_body_type(ty: &Type, binders: &[(String, Var)]) -> Type {
    unrigid(ty, binders)
}

#[must_use]
pub fn unrigid(ty: &Type, fresh: &[(String, Var)]) -> Type {
    match ty {
        Type::Rigid(name) => fresh
            .iter()
            .find(|(n, _)| n == name)
            .map_or_else(|| ty.clone(), |(_, var)| Type::Var(*var)),
        Type::Named { name, arguments } => Type::Named {
            name: name.clone(),
            arguments: arguments.iter().map(|a| unrigid(a, fresh)).collect(),
        },
        Type::Sum(parts) => {
            Type::sum(parts.iter().map(|p| unrigid(p, fresh)).collect())
        }
        Type::Tuple(parts) => {
            Type::Tuple(parts.iter().map(|p| unrigid(p, fresh)).collect())
        }
        Type::Either(parts) => {
            Type::Either(parts.iter().map(|p| unrigid(p, fresh)).collect())
        }
        Type::Both(parts) => {
            Type::Both(parts.iter().map(|p| unrigid(p, fresh)).collect())
        }
        Type::Not(inner) => Type::Not(Box::new(unrigid(inner, fresh))),
        Type::Limited { name, meaning } => Type::Limited {
            name: Box::new(unrigid(name, fresh)),
            meaning: Box::new(unrigid(meaning, fresh)),
        },
        Type::Array { element, length } => Type::Array {
            element: Box::new(unrigid(element, fresh)),
            length: Box::new(unrigid(length, fresh)),
        },
        Type::Function { parameter, result } => {
            Type::function(unrigid(parameter, fresh), unrigid(result, fresh))
        }
        Type::Unit | Type::Number(_) | Type::Var(_) => ty.clone(),
    }
}

/// The members a prelude word performs on the values it walks, by the
/// claims of its declaration in `prelude/prelude.fipe`.
#[must_use]
pub fn walked_members(word: &str) -> &'static [(&'static str, bool)] {
    match word {
        "show" => &[("show", false)],
        "len" => &[("len", false)],
        "read" => &[("read", true)],
        "concat" => &[("concat", false)],
        "sum" => &[("add", false), ("zero", true)],
        "count" => &[("eq", false)],
        "sort" => &[("cmp", false)],
        _ => &[],
    }
}
