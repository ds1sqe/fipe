//! Project resource types and check values against a frozen expectation.
use super::{concrete, Frozen};
use crate::vm::fits::{host_built, parts_fit, Hosted, Mode};
use crate::{
    hir::{self, owned::Forest, Type},
    value::{
        current,
        resource::{ResourceError, ResourceStep, ResourceType},
        typework::{equal, equal_current, materialize, Work},
        Reason, Value,
    },
};
use alloc::{rc::Rc, vec, vec::Vec};

const fn projection_error(reason: &Reason) -> ResourceError {
    if matches!(reason, Reason::Budget) {
        ResourceError::Budget
    } else {
        ResourceError::NonConcrete
    }
}

impl Frozen {
    pub fn project(
        &self,
        path: &[ResourceStep],
        work: &Work,
    ) -> Result<ResourceType, ResourceError> {
        if path.is_empty() {
            return self.direct();
        }
        // Unknown/data-only values cannot expose a resource through these paths.
        if !self.exposes_resources {
            return Err(ResourceError::NotResourceResult);
        }
        let mut selected: Option<Forest> = None;
        for (position, step) in path.iter().enumerate() {
            work.pay(1).map_err(|reason| projection_error(&reason))?;
            let current = selected
                .as_ref()
                .map_or(&self.root.0[0], |forest| &forest.0[0]);
            let next = self.project_step(current, *step, position, work)?;
            selected = Some(next);
        }
        work.pay(1).map_err(|reason| projection_error(&reason))?;
        let selected =
            &selected.as_ref().expect("nonempty path selected a type").0[0];
        let Type::Meaning { index, .. } = selected else {
            return Err(ResourceError::NotResourceResult);
        };
        let template = self
            .templates
            .get(index)
            .ok_or(ResourceError::NonConcrete)?;
        if !template.resource {
            return Err(ResourceError::NotResourceResult);
        }
        if !concrete(selected, work)
            .map_err(|reason| projection_error(&reason))?
        {
            return Err(ResourceError::NonConcrete);
        }
        self.witness(selected, work)
            .map_err(|reason| projection_error(&reason))
    }

    fn project_step(
        &self,
        current: &Type,
        step: ResourceStep,
        position: usize,
        work: &Work,
    ) -> Result<Forest, ResourceError> {
        let invalid = ResourceError::InvalidPath { step: position };
        let empty = hir::Tables::default();
        let (part, parameters, arguments): (&Type, &[usize], &[Type]) = match (
            current, step,
        ) {
            (Type::Tuple(parts), ResourceStep::Tuple(index))
            | (Type::Packed(parts), ResourceStep::Packed(index)) => {
                (parts.get(index).ok_or(invalid)?, &[], &[])
            }
            (Type::Array { element, length }, ResourceStep::Element) if !matches!(length.as_ref(), Type::Number(n) if n.to_u64() == Some(0)) => {
                (element, &[], &[])
            }
            (Type::Meaning { index, arguments }, ResourceStep::Element)
                if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque =>
            {
                (arguments.first().ok_or(invalid)?, &[], &[])
            }
            (
                Type::Meaning { index, arguments },
                ResourceStep::Field { constructor, field },
            ) => {
                let template = self
                    .templates
                    .get(index)
                    .ok_or(ResourceError::NonConcrete)?;
                if template.resource {
                    return Err(invalid);
                }
                let field = template
                    .constructors
                    .get(constructor)
                    .and_then(|fields| fields.get(field))
                    .ok_or(invalid)?;
                (&field.0[0], &template.parameters, arguments)
            }
            _ => return Err(invalid),
        };
        materialize(part, parameters, arguments, &empty, work, &mut Ok)
            .map_err(|reason| projection_error(&reason))
    }
}

impl Frozen {
    pub(in crate::vm) fn mismatch(&self) -> Reason {
        self.misfit("reply")
    }
    #[must_use]
    pub fn input_mismatch(&self) -> Reason {
        self.misfit("input")
    }
    fn misfit(&self, subject: &str) -> Reason {
        if self.ordinary {
            return Reason::Host(alloc::format!(
                "the {subject} is not {}",
                self.label
            ));
        }
        let article = if self
            .label
            .chars()
            .next()
            .is_some_and(|c| "AEIOUaeiou".contains(c))
        {
            "an"
        } else {
            "a"
        };
        Reason::Host(alloc::format!(
            "the {subject} is not {article} {}",
            self.label
        ))
    }
    fn fits_nominal<'v>(
        &self,
        ty: &Type,
        value: &'v Value,
        pending: &mut Vec<(&'v Value, Forest)>,
        work: &Work,
        (empty, tables): (&hir::Tables, &hir::Tables),
    ) -> Result<bool, Reason> {
        let Type::Meaning { index, arguments } = ty else {
            unreachable!("nominal admission")
        };
        let template = &self.templates[index];
        if template.resource {
            let Value::Resource(reference) = value else {
                return Ok(false);
            };
            let nested;
            let expected = if let Some(direct) = &self.direct {
                direct
            } else {
                nested = self.witness(ty, work)?;
                &nested
            };
            let a = &expected.0;
            let b = &reference.resource_type().0;
            if !equal(&a.root.0[0], &b.root.0[0], work, &mut |i, j| {
                Rc::ptr_eq(&a.stamps[i], &b.stamps[j])
            })? {
                return Ok(false);
            }
        } else if Some(*index) == self.prelude.integer {
            if !matches!(value, Value::Int(_) | Value::Big(_)) {
                return Ok(false);
            }
        } else if Some(*index) == self.prelude.f32 {
            if !matches!(value, Value::F32(n) if n.is_finite()) {
                return Ok(false);
            }
        } else if Some(*index) == self.prelude.f64 {
            if !matches!(value, Value::F64(n) if n.is_finite()) {
                return Ok(false);
            }
        } else if Some(*index) == self.prelude.string {
            if !matches!(value, Value::Text(_)) {
                return Ok(false);
            }
        } else if Some(*index) == self.prelude.vec
            || Some(*index) == self.prelude.deque
        {
            let Value::Seq(values) = value else {
                return Ok(false);
            };
            if let Some(element) = arguments.first() {
                for value in values.iter() {
                    pending.push((
                        value,
                        materialize(element, &[], &[], empty, work, &mut Ok)?,
                    ));
                }
            } else if !current::data_only(value, work)? {
                return Ok(false);
            }
        } else if template.constructors.is_empty() {
            return self.fits_opaque(ty, value, tables, work);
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
                pending.push((
                    value,
                    materialize(
                        &field.0[0],
                        &template.parameters,
                        arguments,
                        empty,
                        work,
                        &mut Ok,
                    )?,
                ));
            }
        }
        Ok(true)
    }

    fn fits_opaque(
        &self,
        ty: &Type,
        value: &Value,
        tables: &hir::Tables,
        work: &Work,
    ) -> Result<bool, Reason> {
        let mut hosted = Hosted::new();
        let data = current::data_only(value, work)?;
        let valid = if data {
            host_built(value, ty, (tables, Mode::Entering), work, &mut hosted)?
        } else if let Value::Packed(packed) = value {
            self.associated(ty, packed, work)?
        } else {
            false
        };
        Ok(valid && self.parts_fit(value, ty, (data, hosted), tables, work)?)
    }

    /// Whether `value` is data, all that a type parameter asks for.
    fn wildcard(
        &self,
        ty: &Type,
        value: &Value,
        tables: &hir::Tables,
        work: &Work,
    ) -> Result<bool, Reason> {
        let settled = (true, Hosted::new());
        Ok(current::data_only(value, work)?
            && self.parts_fit(value, ty, settled, tables, work)?)
    }

    /// The parts that `ty` does not tell name meanings the frozen templates
    /// do not hold, so they are read over the current `tables`.
    fn parts_fit(
        &self,
        value: &Value,
        ty: &Type,
        settled: (bool, Hosted),
        tables: &hir::Tables,
        work: &Work,
    ) -> Result<bool, Reason> {
        parts_fit(value, ty, settled, tables, &self.prelude, work)
    }

    pub fn fits(
        &self,
        value: &Value,
        tables: &hir::Tables,
        work: &Work,
    ) -> Result<bool, Reason> {
        if self.ordinary {
            return crate::vm::fits::fits(
                value,
                &self.root.0[0],
                tables,
                &self.prelude,
                work,
            );
        }
        let empty = hir::Tables::default();
        let root =
            materialize(&self.root.0[0], &[], &[], &empty, work, &mut Ok)?;
        let mut pending = vec![(value, root)];
        // As `fits::visit`: one lookup per allocation and one comparison
        // per type it already met.
        let mut seen: alloc::collections::BTreeMap<(u8, usize), Vec<Forest>> =
            alloc::collections::BTreeMap::new();
        while let Some((value, ty)) = pending.pop() {
            work.pay(1)?;
            let ty = &ty.0[0];
            if let Some(identity) = current::allocation(value) {
                work.pay(1)?;
                let met = seen.entry(identity).or_default();
                let mut known = false;
                for expected in met.iter() {
                    work.pay(1)?;
                    if equal(ty, &expected.0[0], work, &mut |a, b| a == b)? {
                        known = true;
                        break;
                    }
                }
                if known {
                    continue;
                }
                met.push(materialize(ty, &[], &[], &empty, work, &mut Ok)?);
            }
            let mut queue = |value, part: &Type| -> Result<(), Reason> {
                pending.push((
                    value,
                    materialize(part, &[], &[], &empty, work, &mut Ok)?,
                ));
                Ok(())
            };
            match (ty, value) {
                (Type::Meaning { .. }, value) => {
                    if !self.fits_nominal(
                        ty,
                        value,
                        &mut pending,
                        work,
                        (&empty, tables),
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
                        self.packed_part(parts, packed, value, work)?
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
                    if !self.wildcard(ty, value, tables, work)? {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
}
impl Frozen {
    fn packed_part<'a>(
        &self,
        parts: &'a [Type],
        packed: &crate::value::Packed,
        value: &Value,
        work: &Work,
    ) -> Result<Option<&'a Type>, Reason> {
        let mut found = None;
        for part in parts {
            let same = if let Some(proof) = packed.association() {
                current::equal_bindings(
                    part,
                    &self.association,
                    packed.source_type(),
                    &proof.bindings,
                    work,
                )?
            } else {
                equal_current(part, packed.source_type(), work)?
            };
            if same {
                found = Some(part);
                break;
            }
        }
        let Some(part) = found else { return Ok(None) };
        if !current::data_only(value, work)?
            && !self.issued_value(value, work)?
        {
            return Ok(None);
        }
        Ok(Some(part))
    }
}
