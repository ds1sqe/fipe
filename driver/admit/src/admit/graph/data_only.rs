//! Type tests that let a reader skip value sources: data-only, primitive and
//! prelude types, and the types a projection reaches.
use super::super::machine;
use super::{invalid, Trace};
use crate::hir::{self, Type};
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::{typework, Prelude};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// Only authentic primitive scalar and Unit places omit value provenance.
/// Other types, including containers and opaque parameters, retain their source.
pub(super) fn primitive_type(ty: &hir::Type, prelude: &Prelude) -> bool {
    matches!(ty, hir::Type::Unit)
        || matches!(ty, hir::Type::Meaning {index, arguments} if arguments.is_empty()
            && [prelude.bool, prelude.integer, prelude.f32, prelude.f64, prelude.string].contains(&Some(*index)))
}

impl Trace<'_> {
    /// Whether every value of type `ty` projected through `fields` (the
    /// outermost field last, as `SourceWork` pops them) is a primitive
    /// scalar, on each constructor that has the projected field.
    pub(super) fn projected_primitive(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        Ok(self
            .projected(program, ty, fields, meter)?
            .is_some_and(|types| {
                !types.is_empty()
                    && types.iter().all(|ty| primitive_type(ty, &self.prelude))
            }))
    }

    /// Whether no argument type is a meaning outside the prelude at its
    /// top: a native reads prelude values directly, but folds a written
    /// meaning through its `Items` implementation.
    pub(super) fn prelude_arguments(
        program: &crate::mir::Program,
        types: &[hir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let tables = program.tables.borrow();
        for ty in types {
            meter.work(1)?;
            if let hir::Type::Meaning { index, .. } = ty {
                let meaning = tables.meanings.get(*index).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                if Some(meaning.namespace) != tables.prelude_namespace {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Whether the monomorphic global `definition`, projected through
    /// `fields`, is [`Self::data_only`].
    pub(super) fn data_global(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let ty = {
            let tables = program.tables.borrow();
            let Some(definition) = tables.definitions.get(definition) else {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            };
            if !definition.parameters.is_empty()
                || !definition.hidden.is_empty()
            {
                return Ok(false);
            }
            typework::copy_type(&definition.ty, meter)?
        };
        self.projected_data_only(program, &ty.0[0], fields, meter)
    }

    /// Whether parameter `local` of `body` in the `meanings` context,
    /// projected through `fields`, is [`Self::data_only`] and not a
    /// primitive scalar (which needs no source at all).
    pub(super) fn data_local(
        &self,
        program: &crate::mir::Program,
        place: (usize, usize),
        meanings: &[hir::Type],
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(ty) = machine::parameter_type(
            program,
            self.shapes,
            place.0,
            place.1,
            meanings,
            meter,
        )?
        else {
            return Ok(false);
        };
        Ok(!(fields.is_empty() && primitive_type(&ty, &self.prelude))
            && self.projected_data_only(program, &ty, fields, meter)?)
    }

    /// Whether parameter `local` of `body` in the `meanings` context needs no
    /// source where a call joins: it is data-only and its type contains no
    /// type without constructors outside the prelude. A value of such a type
    /// made only of limits is packed and may hold a function. The type of a
    /// Host's own values looks the same here and keeps its source too.
    pub(super) fn built_local(
        &self,
        program: &crate::mir::Program,
        place: (usize, usize),
        meanings: &[hir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let ty = machine::parameter_type(
            program,
            self.shapes,
            place.0,
            place.1,
            meanings,
            meter,
        )?;
        ty.map_or(Ok(false), |ty| self.data(program, &ty, false, meter))
    }

    /// Whether every value of type `ty` projected through `fields` is
    /// [`Self::data_only`], on each constructor that has the field.
    pub(super) fn projected_data_only(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(types) = self.projected(program, ty, fields, meter)? else {
            return Ok(false);
        };
        if types.is_empty() {
            return Ok(false);
        }
        for ty in &types {
            if !self.data_only(program, ty, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether a Host reply part of type `ty` needs no value source: a
    /// callable, which the reply gate traces and binds, data-only
    /// ([`Self::data_only`]), or a tuple of those. A callable inside other
    /// data stays unknown.
    fn reply_gated(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        match ty {
            hir::Type::Function { .. } => Ok(true),
            hir::Type::Tuple(parts) => {
                for part in parts {
                    if !self.reply_gated(program, part, meter)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ty => self.data_only(program, ty, meter),
        }
    }

    /// Whether every type `fields` can project out of a Host reply of type
    /// `ty` is [`Self::reply_gated`].
    pub(super) fn reply_part_gated(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(types) = self.projected(program, ty, fields, meter)? else {
            return Ok(false);
        };
        if types.is_empty() {
            return Ok(false);
        }
        for ty in &types {
            if !self.reply_gated(program, ty, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether every value of the concrete type `ty` is plain data: built
    /// only from scalars, tuples, arrays, `Vec`/`Deque`, non-resource
    /// meanings with constructors and opaque non-resource meanings outside
    /// the prelude, so no part of it is a callable, a packed witness or a
    /// resource that code can reach. Such a value selects no code, so a
    /// reader of it needs no value source: the reply gate refuses any
    /// value that does not fit its result type. An opaque value is the
    /// Host's own and no code can open it, but its tag is whatever the
    /// Host built, so `walked_row` leaves a row the ordinary machine
    /// selects by tag unmodelled at such a type. A parameter (an open
    /// generic) is not data-only.
    pub(super) fn data_only(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        self.data(program, ty, true, meter)
    }

    /// [`Self::data_only`]; without `unbuilt` also no type without
    /// constructors outside the prelude stands in `ty`, not even as an
    /// argument no field has.
    fn data(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        unbuilt: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        // ponytail: the same visit cap as `walk_modeled` stands in for a
        // finite-shape proof of non-uniform recursive types.
        const VISITS: usize = 64;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let tables = program.tables.borrow();
        let mut seen: Vec<hir::Type> = Vec::new();
        let mut pending =
            core::mem::take(&mut typework::copy_type(ty, meter)?.0);
        while let Some(ty) = pending.pop() {
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if primitive_type(&ty, &self.prelude)
                || matches!(ty, hir::Type::Number(_))
                || seen.contains(&ty)
            {
                continue;
            }
            if seen.len() == VISITS {
                return Ok(false);
            }
            meter.nodes(1)?;
            seen.push(ty.clone());
            let mut push =
                |ty: &Type, parameters: &[usize], arguments: &[Type]| {
                    let mut ty = typework::project_type(
                        ty, parameters, arguments, &tables, meter,
                    )?;
                    pending.append(&mut ty.0);
                    Ok::<_, RunError>(())
                };
            match &ty {
                hir::Type::Tuple(parts) => {
                    for part in parts {
                        push(part, &[], &[])?;
                    }
                }
                hir::Type::Array { element, .. } => push(element, &[], &[])?,
                hir::Type::Meaning { index, arguments } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    if meaning.resource {
                        return Ok(false);
                    }
                    let list = [self.prelude.vec, self.prelude.deque]
                        .contains(&Some(*index));
                    if meaning.constructors.is_empty()
                        && !list
                        && (!unbuilt
                            || Some(meaning.namespace)
                                == tables.prelude_namespace)
                    {
                        return Ok(false);
                    }
                    if list || !unbuilt {
                        for argument in arguments {
                            push(argument, &[], &[])?;
                        }
                    }
                    for constructor in &meaning.constructors {
                        for field in &constructor.fields {
                            push(&field.ty, &meaning.parameters, arguments)?;
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Every type `fields` (innermost last) can project out of `ty`, or
    /// `None` where a projection is not a field of it.
    fn projected(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<Vec<hir::Type>>, RunError> {
        let tables = program.tables.borrow();
        let mut current =
            core::mem::take(&mut typework::copy_type(ty, meter)?.0);
        for field in fields.iter().rev() {
            let mut next = Vec::new();
            for ty in &current {
                meter.work(1)?;
                if !self.field_types(&tables, ty, *field, &mut next, meter)? {
                    return Ok(None);
                }
            }
            current = next;
        }
        Ok(Some(current))
    }

    /// Append to `next` every type field `field` of `ty` can hold; `false`
    /// where `field` is not a field of `ty`.
    fn field_types(
        &self,
        tables: &hir::Tables,
        ty: &hir::Type,
        field: usize,
        next: &mut Vec<hir::Type>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut projected =
            |ty: &hir::Type, parameters: &[usize], arguments: &[hir::Type]| {
                let mut ty = typework::project_type(
                    ty, parameters, arguments, tables, meter,
                )?;
                next.append(&mut ty.0);
                Ok::<_, RunError>(())
            };
        match ty {
            hir::Type::Tuple(parts) => match parts.get(field) {
                Some(part) => projected(part, &[], &[])?,
                None => return Ok(false),
            },
            hir::Type::Array { element, .. } => {
                projected(element, &[], &[])?;
            }
            hir::Type::Meaning { index, arguments }
                if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque =>
            {
                projected(arguments.first().ok_or_else(invalid)?, &[], &[])?;
            }
            hir::Type::Meaning { index, arguments } => {
                let meaning =
                    tables.meanings.get(*index).ok_or_else(invalid)?;
                for constructor in &meaning.constructors {
                    if let Some(original) = constructor.fields.get(field) {
                        projected(
                            &original.ty,
                            &meaning.parameters,
                            arguments,
                        )?;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
