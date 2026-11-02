use super::{signature_with_work, Error, Kind, Reason};
use crate::ast::{
    Entry, ExprKind, ImplMember, ItemKind, Module, TypeId, TypeKind,
};
use alloc::{collections::BTreeMap, string::String, vec::Vec};
use core::convert::Infallible;

/// Declaration-time spot rules, shared with program checking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Duplicate(String),
    AmbiguousFlag(char),
    SelfNotLast,
}

pub fn check(module: &Module) -> Vec<Error> {
    check_with_work(module, &mut |_| Ok::<_, Infallible>(()))
        .unwrap_or_else(|never| match never {})
}

pub(crate) fn check_with_work<E>(
    module: &Module,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<Vec<Error>, E> {
    let mut errors = Vec::new();
    work(module.entries.len() as u64)?;
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { ty, .. } => {
                signature_spots(module, *ty, false, &mut errors, work)?;
            }
            ItemKind::Impl { members, .. } => {
                work(members.len() as u64)?;
                for member in members {
                    if let ImplMember::Named {
                        annotation: Some(ty),
                        value,
                        ..
                    } = member
                    {
                        signature_spots(
                            module,
                            *ty,
                            value.is_none(),
                            &mut errors,
                            work,
                        )?;
                    }
                }
            }
            ItemKind::Type {
                members: Some(members),
                ..
            } => {
                work(members.len() as u64)?;
                let mut fields = Vec::new();
                for member in members {
                    match member {
                        crate::ast::Member::Field(field) => {
                            work(1)?;
                            fields.push(field);
                        }
                        crate::ast::Member::Constructor { fields, .. } => {
                            let found =
                                validate_fields(module, fields.iter(), work)?;
                            work(found.len() as u64)?;
                            errors.extend(found);
                        }
                    }
                }
                let found = validate_fields(module, fields.into_iter(), work)?;
                work(found.len() as u64)?;
                errors.extend(found);
            }
            _ => {}
        }
    }
    work(module.expressions.len() as u64)?;
    for expression in &module.expressions {
        if let ExprKind::Bind {
            annotation: Some(ty),
            ..
        } = expression.kind
        {
            signature_spots(module, ty, false, &mut errors, work)?;
        }
    }
    Ok(errors)
}

fn validate_fields<'a, E>(
    module: &Module,
    fields: impl Iterator<Item = &'a crate::ast::Field>,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<Vec<Error>, E> {
    let mut spots = Vec::new();
    for field in fields {
        work(1)?;
        work(field.name.segments.last().map_or(0, String::len) as u64)?;
        work(1)?;
        spots.push((
            field.name.segments.last().cloned(),
            is_bool(module, field.ty, 0, work)?,
            field.name.span,
        ));
    }
    validate_with_work(&spots, false, work)
}

fn signature_spots<E>(
    module: &Module,
    ty: TypeId,
    supplied: bool,
    errors: &mut Vec<Error>,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<(), E> {
    let Kind::Function { spots, .. } = signature_with_work(module, ty, work)?
    else {
        return Ok(());
    };
    work(spots.len() as u64)?;
    let mut classified = Vec::new();
    for spot in spots {
        work(spot.name.as_ref().map_or(0, String::len) as u64)?;
        work(1)?;
        classified.push((
            spot.name,
            is_bool(module, spot.ty, 0, work)?,
            spot.span,
        ));
    }
    let found = validate_with_work(&classified, supplied, work)?;
    work(found.len() as u64)?;
    errors.extend(found);
    Ok(())
}

pub fn validate(
    spots: &[(Option<String>, bool, crate::token::Span)],
    supplied: bool,
) -> Vec<Error> {
    validate_with_work(spots, supplied, &mut |_| Ok::<_, Infallible>(()))
        .unwrap_or_else(|never| match never {})
}

fn validate_with_work<E>(
    spots: &[(Option<String>, bool, crate::token::Span)],
    supplied: bool,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<Vec<Error>, E> {
    work(spots.len() as u64)?;
    let mut errors = Vec::new();
    let mut names = BTreeMap::new();
    let mut letters = BTreeMap::new();
    for (index, (name, is_bool, span)) in spots.iter().enumerate() {
        let Some(name) = name else { continue };
        work(name.len() as u64)?;
        let problem = if names.insert(name, index).is_some() {
            Some(Problem::Duplicate(name.clone()))
        } else if supplied && name == "self" && index + 1 != spots.len() {
            Some(Problem::SelfNotLast)
        } else if *is_bool {
            name.chars().next().and_then(|letter| {
                letters
                    .insert(letter, index)
                    .map(|_| Problem::AmbiguousFlag(letter))
            })
        } else {
            None
        };
        if let Some(problem) = problem {
            work(1)?;
            errors.push(Error {
                span: *span,
                reason: Reason::Spots { problem },
            });
        }
    }
    Ok(errors)
}

fn is_bool<E>(
    module: &Module,
    ty: TypeId,
    depth: usize,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    work(1)?;
    if depth > crate::parse::MAX_NESTING {
        return Ok(false);
    }
    match &module.types[ty.0].kind {
        TypeKind::Named { name, .. } => {
            if name.segments.len() != 1 {
                return Ok(false);
            }
            work(module.entries.len() as u64)?;
            for entry in &module.entries {
                if let Entry::Item(crate::ast::Item {
                    kind:
                        ItemKind::Type {
                            name: declared,
                            base,
                            ..
                        },
                    ..
                }) = entry
                {
                    work(declared.segments.len() as u64)?;
                    for segment in &declared.segments {
                        work(segment.len() as u64)?;
                    }
                    if declared.segments == name.segments {
                        return match base {
                            Some(base) => {
                                is_bool(module, *base, depth + 1, work)
                            }
                            None => Ok(false),
                        };
                    }
                }
            }
            Ok(name.segments[0] == "Bool")
        }
        TypeKind::Labeled { ty, .. } => is_bool(module, *ty, depth + 1, work),
        TypeKind::Both(parts) => {
            work(parts.len() as u64)?;
            for ty in parts {
                if is_bool(module, *ty, depth + 1, work)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn metered_spots_preserve_rules_and_stop_at_the_work_boundary() {
        let module = crate::parse::parse(crate::lex::lex(
            "type Flag: Bool\ntype R {first: Flag, further: Flag}",
        ))
        .unwrap();
        let mut required = 0_u64;
        let expected = super::check(&module);
        assert!(!expected.is_empty());
        let checked = super::check_with_work(&module, &mut |amount| {
            required = required.checked_add(amount).unwrap();
            Ok::<_, ()>(())
        })
        .unwrap();
        assert_eq!(checked, expected);
        for maximum in [required, required - 1] {
            let mut spent = 0_u64;
            let result = super::check_with_work(&module, &mut |amount| {
                spent = spent.checked_add(amount).ok_or(())?;
                if spent > maximum {
                    Err(())
                } else {
                    Ok(())
                }
            });
            if maximum == required {
                assert_eq!(result.unwrap(), expected);
            } else {
                assert_eq!(result, Err(()));
            }
        }
    }
}
