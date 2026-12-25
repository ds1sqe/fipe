//! Frozen expectation fitting copied from `backend/vm/src/vm/resource/fits.rs`.
use super::{
    allocation, copy, data_only, equal_bindings, equal_current, receiver,
    resource_value, Frozen,
};
use crate::ops::{
    dispatch::Types,
    fits::{host_built, Hosted},
    pay, Faulted,
};
use fipe_hir::hir::{self, Type};
use fipe_value::value::{Packed, Value};
use std::collections::BTreeMap;

impl Frozen {
    /// The type a mismatched value is not, with its article.
    pub(in crate::ops) fn named(&self) -> String {
        let vowel = self
            .label
            .chars()
            .next()
            .is_some_and(|c| "AEIOUaeiou".contains(c));
        format!("{} {}", if vowel { "an" } else { "a" }, self.label)
    }

    /// `Frozen::fits` when the run charges resources; a resource value's
    /// identities are read over `tables`, the run's.
    pub(in crate::ops) fn fits(
        &self,
        value: &Value,
        tables: &hir::Tables,
        node: usize,
    ) -> Result<bool, Faulted> {
        let empty = hir::Tables::default();
        let root = copy(&empty, &self.root.0[0], &[], &[], node)?;
        let mut pending = vec![(value, Types(vec![root]))];
        let mut seen: BTreeMap<(u8, usize), Vec<Types>> = BTreeMap::new();
        while let Some((value, owned)) = pending.pop() {
            pay(1, node)?;
            let ty = &owned.0[0];
            if let Some(identity) = allocation(value) {
                pay(1, node)?;
                let met = seen.entry(identity).or_default();
                let mut known = false;
                for expected in met.iter() {
                    pay(1, node)?;
                    if equal_current(ty, &expected.0[0], node)? {
                        known = true;
                        break;
                    }
                }
                if known {
                    continue;
                }
                met.push(Types(vec![copy(&empty, ty, &[], &[], node)?]));
            }
            let mut queue = |value, part: &Type| {
                let copied = copy(&empty, part, &[], &[], node)?;
                pending.push((value, Types(vec![copied])));
                Ok::<_, Faulted>(())
            };
            match (ty, value) {
                (Type::Meaning { .. }, value) => {
                    if !self.fits_nominal(
                        ty,
                        (value, tables),
                        &mut pending,
                        node,
                    )? {
                        return Ok(false);
                    }
                }
                (Type::Unit, Value::Unit)
                | (Type::Function { .. }, Value::Function(_)) => {}
                (Type::Tuple(parts), Value::Tuple(values)) => {
                    if parts.len() != values.len() {
                        return Ok(false);
                    }
                    for (part, value) in parts.iter().zip(values.iter()) {
                        queue(value, part)?;
                    }
                }
                (Type::Array { element, length }, Value::Seq(values)) => {
                    if let Type::Number(length) = length.as_ref() {
                        if length.to_u64() != u64::try_from(values.len()).ok() {
                            return Ok(false);
                        }
                    }
                    for value in values.iter() {
                        queue(value, element)?;
                    }
                }
                (Type::Packed(parts), Value::Packed(packed)) => {
                    let Some(part) =
                        self.packed_part(parts, packed, value, node)?
                    else {
                        return Ok(false);
                    };
                    queue(packed.value(), part)?;
                }
                (
                    Type::Parameter(_)
                    | Type::Session(_)
                    | Type::Number(_)
                    | Type::All(_)
                    | Type::Not(_)
                    | Type::Sum(_),
                    _,
                ) => {
                    if !data_only(value, node)?
                        || !receiver::parts_fit(
                            value,
                            ty,
                            Hosted::new(),
                            tables,
                            &self.prelude,
                            node,
                        )?
                    {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn fits_nominal<'v>(
        &self,
        ty: &Type,
        (value, tables): (&'v Value, &hir::Tables),
        pending: &mut Vec<(&'v Value, Types)>,
        node: usize,
    ) -> Result<bool, Faulted> {
        let Type::Meaning { index, arguments } = ty else {
            unreachable!("nominal admission")
        };
        let empty = hir::Tables::default();
        let template = &self.templates[index];
        let prelude = &self.prelude;
        if template.resource {
            let Value::Resource(reference) = value else {
                return Ok(false);
            };
            // The expected witness: the root's, paid at capture, or this
            // type's now.
            if !self.direct {
                self.witness(ty, node)?;
            }
            // The VM compares the two witnesses identity by identity; one
            // run has one context, where an identity is a current meaning.
            // ponytail: an identity of another or a retired context fails
            // the whole type at once, unpaid, where the VM pays the walk
            // to it; the std host issues none. A per-identity answer from
            // `current_type` would close it.
            let Ok(actual) =
                reference.resource_type().current_type(tables, None).0
            else {
                return Ok(false);
            };
            let actual = Types(vec![actual]);
            return equal_current(ty, &actual.0[0], node);
        } else if Some(*index) == prelude.integer {
            return Ok(matches!(value, Value::Int(_) | Value::Big(_)));
        } else if Some(*index) == prelude.f32 {
            return Ok(matches!(value, Value::F32(n) if n.is_finite()));
        } else if Some(*index) == prelude.f64 {
            return Ok(matches!(value, Value::F64(n) if n.is_finite()));
        } else if Some(*index) == prelude.string {
            return Ok(matches!(value, Value::Text(_)));
        } else if Some(*index) == prelude.vec || Some(*index) == prelude.deque {
            let Value::Seq(values) = value else {
                return Ok(false);
            };
            if let Some(element) = arguments.first() {
                for value in values.iter() {
                    let copied = copy(&empty, element, &[], &[], node)?;
                    pending.push((value, Types(vec![copied])));
                }
            } else if !data_only(value, node)? {
                return Ok(false);
            }
        } else if template.constructors.is_empty() {
            if !data_only(value, node)? {
                // A pack would be checked against the identities this
                // expectation issued (see the module doc).
                return match value {
                    Value::Packed(_) => Err(resource_value(node)),
                    _ => Ok(false),
                };
            }
            let mut hosted = Hosted::new();
            return Ok(host_built(
                value,
                ty,
                (tables, true),
                &mut hosted,
                &mut |units| pay(units, node),
            )? && receiver::parts_fit(
                value, ty, hosted, tables, prelude, node,
            )?);
        } else {
            let Value::Record(record) = value else {
                return Ok(false);
            };
            if record.meaning != *index {
                return Ok(false);
            }
            let Some(fields) = template.constructors.get(record.constructor)
            else {
                return Ok(false);
            };
            if fields.len() != record.fields.len() {
                return Ok(false);
            }
            for (field, value) in fields.iter().zip(&record.fields) {
                let copied = copy(
                    &empty,
                    &field.0[0],
                    &template.parameters,
                    arguments,
                    node,
                )?;
                pending.push((value, Types(vec![copied])));
            }
        }
        Ok(true)
    }

    fn packed_part<'a>(
        &self,
        parts: &'a [Type],
        packed: &Packed,
        value: &Value,
        node: usize,
    ) -> Result<Option<&'a Type>, Faulted> {
        let mut found = None;
        for part in parts {
            if equal_bindings(part, &self.association, packed, node)? {
                found = Some(part);
                break;
            }
        }
        let Some(part) = found else { return Ok(None) };
        if !data_only(value, node)? {
            return Err(resource_value(node));
        }
        Ok(Some(part))
    }
}
