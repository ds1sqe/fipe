//! Accounting before the existing bounded, iterative source-type copier.
use super::{invalid, Meter, TransferBound, TransferError};
use crate::{
    resolve::Origin,
    types::{SourceTypes, Type},
};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};

/// Whether `ty` nests at most `limit` levels deep, found without recursion.
fn nests_within(ty: &Type, limit: usize) -> bool {
    let mut pending = alloc::vec![(ty, 1_usize)];
    while let Some((ty, depth)) = pending.pop() {
        if depth > limit {
            return false;
        }
        pending.extend(ty.children().map(|child| (child, depth + 1)));
    }
    true
}

impl Meter {
    pub(crate) fn pattern(
        &mut self,
        root: &crate::ir::Pattern,
    ) -> Result<crate::admission::producer::Patterns, TransferError> {
        use crate::ir::PatternKind as P;
        let mut pending = Vec::new();
        self.grow(&mut pending, 1)?;
        pending.push((root, 1_usize));
        while let Some((pattern, depth)) = pending.pop() {
            self.work(1)?;
            self.depth(depth)?;
            self.add(TransferBound::Bytes, 17)?;
            self.allocation::<crate::ir::Pattern>(8)?;
            let depth = depth.checked_add(1).ok_or_else(invalid)?;
            match &pattern.kind {
                P::Any => (),
                P::Slot(_) => self.add(TransferBound::Bytes, 8)?,
                P::Literal {
                    value: _,
                    equality: _,
                    self_spot: _,
                } => self.add(TransferBound::Bytes, 24)?,
                P::Constructor {
                    meaning: _,
                    constructor: _,
                    parts,
                }
                | P::List(parts)
                | P::Tuple(parts) => {
                    self.payload::<crate::ir::Pattern>(parts.len())?;
                    self.add(
                        TransferBound::Bytes,
                        if matches!(
                            pattern.kind,
                            P::Constructor {
                                meaning: _,
                                constructor: _,
                                parts: _
                            }
                        ) {
                            24
                        } else {
                            8
                        },
                    )?;
                    self.grow(&mut pending, parts.len())?;
                    pending.extend(parts.iter().map(|part| (part, depth)));
                }
                P::Record {
                    meaning: _,
                    constructor: _,
                    fields,
                } => {
                    self.payload::<(usize, crate::ir::Pattern)>(fields.len())?;
                    self.add(
                        TransferBound::Bytes,
                        fields
                            .len()
                            .checked_mul(8)
                            .and_then(|count| count.checked_add(24))
                            .ok_or_else(invalid)?,
                    )?;
                    self.grow(&mut pending, fields.len())?;
                    pending
                        .extend(fields.iter().map(|(_, part)| (part, depth)));
                }
                P::Side { good: _, payload } => {
                    self.add(TransferBound::Bytes, 2)?;
                    if let Some(payload) = payload {
                        self.payload::<crate::ir::Pattern>(1)?;
                        self.grow(&mut pending, 1)?;
                        pending.push((payload, depth));
                    }
                }
                P::Gate { predicate, payload } => {
                    self.payload::<crate::ir::Pattern>(1)?;
                    self.reserve_predicate(predicate)?;
                    self.grow(&mut pending, 1)?;
                    pending.push((payload, depth));
                }
                P::Tag {
                    meaning: _,
                    payload,
                } => {
                    self.payload::<crate::ir::Pattern>(1)?;
                    self.add(TransferBound::Bytes, 8)?;
                    self.grow(&mut pending, 1)?;
                    pending.push((payload, depth));
                }
            }
        }
        let pattern = crate::admission::producer::Copier {
            meter: Rc::clone(&self.run),
        }
        .pattern(root)?;
        Ok(crate::admission::producer::Patterns(alloc::vec![pattern]))
    }

    /// Iterative value-DAG heights include paths through already seen aliases.
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive value-DAG height walk"
    )]
    pub(crate) fn value_depth(
        &mut self,
        root: &crate::value::Value,
    ) -> Result<(), TransferError> {
        use crate::value::Value as V;
        fn key(value: &V) -> Option<(u8, usize)> {
            match value {
                V::Seq(value) | V::Tuple(value) => {
                    Some((0, Rc::as_ptr(value) as usize))
                }
                V::Record(value) => Some((1, Rc::as_ptr(value) as usize)),
                V::Function(value) => Some((2, Rc::as_ptr(value) as usize)),
                V::Packed(value) => Some((3, Rc::as_ptr(value) as usize)),
                V::Unit
                | V::Int(_)
                | V::Big(_)
                | V::F32(_)
                | V::F64(_)
                | V::Text(_)
                | V::Meaning(_)
                | V::Resource(_) => None,
            }
        }
        fn children<'a>(
            value: &'a V,
            mut visit: impl FnMut(&'a V) -> Result<(), TransferError>,
        ) -> Result<(), TransferError> {
            match value {
                V::Seq(values) | V::Tuple(values) => {
                    for value in values.iter() {
                        visit(value)?;
                    }
                }
                V::Record(record) => {
                    for value in &record.fields {
                        visit(value)?;
                    }
                }
                V::Function(function) => {
                    for value in
                        function.captures.iter().chain(&function.filled)
                    {
                        visit(value)?;
                    }
                }
                V::Packed(packed) => visit(packed.value())?,
                V::Unit
                | V::Int(_)
                | V::Big(_)
                | V::F32(_)
                | V::F64(_)
                | V::Text(_)
                | V::Meaning(_)
                | V::Resource(_) => (),
            }
            Ok(())
        }
        type Height = ((u8, usize), Option<usize>);
        type Heights = BTreeMap<(u8, usize), Option<usize>>;
        fn find(
            value: &V,
            seen: &Heights,
            meter: &Meter,
        ) -> Result<Option<Height>, TransferError> {
            let Some(key) = key(value) else {
                return Ok(None);
            };
            meter.identity_work(seen.len())?;
            Ok(seen.get(&key).map(|height| (key, *height)))
        }
        let mut seen = Heights::new();
        let mut pending = Vec::new();
        self.grow(&mut pending, 1)?;
        pending.push((root, 1_usize, false));
        while let Some((value, depth, leave)) = pending.pop() {
            self.work(1)?;
            self.depth(depth)?;
            let Some(key) = key(value) else {
                continue;
            };
            let prior = find(value, &seen, self)?;
            if leave {
                let mut height = 1;
                children(value, |child| {
                    let child = match find(child, &seen, self)? {
                        Some((_, Some(height))) => height,
                        Some((_, None)) => return Err(invalid()),
                        None => 1,
                    };
                    height =
                        height.max(child.checked_add(1).ok_or_else(invalid)?);
                    Ok(())
                })?;
                let (index, _) = prior.ok_or_else(invalid)?;
                self.identity_work(seen.len())?;
                *seen.get_mut(&index).ok_or_else(invalid)? = Some(height);
                self.depth(depth.checked_add(height - 1).ok_or_else(invalid)?)?;
            } else if let Some((_, height)) = prior {
                let height = height.ok_or_else(invalid)?;
                self.depth(depth.checked_add(height - 1).ok_or_else(invalid)?)?;
            } else {
                self.identity_insert::<(u8, usize), Option<usize>>(seen.len())?;
                seen.insert(key, None);
                self.grow(&mut pending, 1)?;
                pending.push((value, depth, true));
                let depth = depth.checked_add(1).ok_or_else(invalid)?;
                children(value, |child| {
                    self.grow(&mut pending, 1)?;
                    pending.push((child, depth, false));
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    pub(crate) fn substitution(
        &mut self,
        source: &crate::types::Subst,
    ) -> Result<crate::types::Subst, TransferError> {
        self.add(TransferBound::Bytes, 16)?;
        self.add(TransferBound::Bytes, source.bindings().len())?;
        self.payload::<Option<Type>>(source.bindings().len())?;
        // The existing copier uses push growth; reserve all requested capacities.
        self.allocation::<Option<Type>>(
            source.bindings().len().checked_mul(4).ok_or_else(invalid)?,
        )?;
        self.payload::<(Type, Type)>(source.saved_lengths().len())?;
        self.allocation::<(Type, Type)>(
            source
                .saved_lengths()
                .len()
                .checked_mul(4)
                .ok_or_else(invalid)?,
        )?;
        for ty in source.bindings().iter().flatten() {
            self.reserve_source_type(ty)?;
        }
        for (left, right) in source.saved_lengths() {
            self.reserve_source_type(left)?;
            self.reserve_source_type(right)?;
        }
        // Preserve the owner's exact saved equations, excluding trial state.
        let mut failure = None;
        let mut charge = |nodes: usize, edges: usize, work: u64| {
            self.run
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    members: 0,
                    work,
                })
                .map_err(|error| {
                    failure = Some(TransferError::from(error));
                })
        };
        source
            .copied_using(&mut crate::types::TypeWork::bounded(&mut charge))
            .map_err(|_| failure.unwrap_or_else(invalid))
    }

    pub(crate) fn ir_type(
        &mut self,
        source: &crate::ir::Type,
    ) -> Result<crate::value::resource::Forest, TransferError> {
        self.reserve_ir_type(source)?;
        Ok(crate::vm::admission::copy_type(
            source,
            &Rc::clone(&self.run),
        )?)
    }

    fn reserve_ir_type(
        &mut self,
        source: &crate::ir::Type,
    ) -> Result<(), TransferError> {
        use crate::ir::Type as T;
        let mut pending = Vec::new();
        self.grow(&mut pending, 1)?;
        pending.push((source, 1_usize));
        while let Some((ty, depth)) = pending.pop() {
            self.work(1)?;
            self.depth(depth)?;
            self.allocation::<T>(8)?;
            self.add(TransferBound::Bytes, 1)?;
            let count = match ty {
                T::Unit => 0,
                T::Parameter(_) | T::Session(_) => {
                    self.add(TransferBound::Bytes, 8)?;
                    0
                }
                T::Number(number) => {
                    let bytes = number
                        .bit_length()
                        .div_ceil(64)
                        .checked_mul(8)
                        .ok_or_else(invalid)?;
                    self.add(
                        TransferBound::Bytes,
                        bytes.checked_add(8).ok_or_else(invalid)?,
                    )?;
                    self.add(TransferBound::Payload, bytes)?;
                    self.allocation::<u8>(bytes)?;
                    0
                }
                T::Meaning {
                    index: _,
                    arguments,
                } => {
                    self.add(TransferBound::Bytes, 8)?;
                    arguments.len()
                }
                T::Tuple(parts)
                | T::Packed(parts)
                | T::All(parts)
                | T::Sum(parts) => parts.len(),
                T::Not(_) => 1,
                T::Array {
                    element: _,
                    length: _,
                }
                | T::Function {
                    parameter: _,
                    result: _,
                } => 2,
            };
            self.payload::<T>(count)?;
            self.grow(&mut pending, count)?;
            let depth = depth
                .checked_add(1)
                .ok_or_else(|| super::bounded(TransferBound::Depth))?;
            match ty {
                T::Meaning {
                    index: _,
                    arguments: parts,
                }
                | T::Tuple(parts)
                | T::Packed(parts)
                | T::All(parts)
                | T::Sum(parts) => {
                    self.add(TransferBound::Bytes, 8)?;
                    pending.extend(parts.iter().map(|part| (part, depth)));
                }
                T::Not(inner) => pending.push((inner, depth)),
                T::Array {
                    element: first,
                    length: second,
                }
                | T::Function {
                    parameter: first,
                    result: second,
                } => {
                    pending.push((first, depth));
                    pending.push((second, depth));
                }
                T::Unit | T::Parameter(_) | T::Session(_) | T::Number(_) => (),
            }
        }
        Ok(())
    }

    pub(crate) fn predicate(
        &mut self,
        source: &crate::ir::Predicate,
    ) -> Result<crate::value::resource::Predicates, TransferError> {
        self.reserve_predicate(source)?;
        Ok(crate::vm::admission::copy_predicate(
            source,
            &Rc::clone(&self.run),
        )?)
    }

    fn reserve_predicate(
        &mut self,
        source: &crate::ir::Predicate,
    ) -> Result<(), TransferError> {
        use crate::ir::Predicate as P;
        let mut pending = Vec::new();
        self.grow(&mut pending, 1)?;
        pending.push((source, 1_usize));
        while let Some((predicate, depth)) = pending.pop() {
            self.work(1)?;
            self.depth(depth)?;
            self.allocation::<P>(8)?;
            self.add(TransferBound::Bytes, 1)?;
            let count = match predicate {
                P::All(parts) | P::Any(parts) => parts.len(),
                P::Function {
                    parameter: _,
                    result: _,
                } => 2,
                P::Not(_) => 1,
                P::Nonzero { when_integer: _ }
                | P::Test {
                    index: _,
                    meanings: _,
                } => 0,
            };
            self.payload::<P>(count)?;
            self.grow(&mut pending, count)?;
            let depth = depth
                .checked_add(1)
                .ok_or_else(|| super::bounded(TransferBound::Depth))?;
            match predicate {
                P::All(parts) | P::Any(parts) => {
                    self.add(TransferBound::Bytes, 8)?;
                    pending.extend(parts.iter().map(|part| (part, depth)));
                }
                P::Function { parameter, result } => {
                    pending.push((parameter, depth));
                    pending.push((result, depth));
                }
                P::Not(inner) => pending.push((inner, depth)),
                P::Nonzero { when_integer: _ } => {
                    self.add(TransferBound::Bytes, 1)?;
                }
                P::Test { index: _, meanings } => {
                    self.add(TransferBound::Bytes, 16)?;
                    self.payload::<crate::ir::Type>(meanings.len())?;
                    for meaning in meanings {
                        self.reserve_ir_type(meaning)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn magnitude(
        &mut self,
        value: &crate::token::Magnitude,
    ) -> Result<crate::token::Magnitude, TransferError> {
        let bytes = value
            .bit_length()
            .div_ceil(64)
            .checked_mul(8)
            .ok_or_else(invalid)?;
        self.work(bytes)?;
        self.add(
            TransferBound::Bytes,
            bytes.checked_add(8).ok_or_else(invalid)?,
        )?;
        self.add(TransferBound::Payload, bytes)?;
        self.allocation::<u8>(bytes)?;
        Ok(value.clone())
    }

    pub(crate) fn literal(
        &mut self,
        source: &crate::ast::Literal,
    ) -> Result<crate::ast::Literal, TransferError> {
        use crate::{
            ast::Literal as L,
            token::{Affixed, Written as W},
        };
        self.node()?;
        self.add(TransferBound::Bytes, 1)?;
        Ok(match source {
            L::Unit => L::Unit,
            L::Int {
                negative,
                magnitude,
                radix,
                digits,
            } => {
                self.add(TransferBound::Bytes, 13)?;
                L::Int {
                    negative: *negative,
                    magnitude: self.magnitude(magnitude)?,
                    radix: *radix,
                    digits: *digits,
                }
            }
            L::Float(text) => L::Float(self.text(text)?),
            L::Str { value, raw } => {
                self.add(TransferBound::Bytes, 1)?;
                L::Str {
                    value: self.text(value)?,
                    raw: *raw,
                }
            }
            L::Affixed(value) => {
                self.payload::<Affixed>(1)?;
                self.allocation::<Affixed>(1)?;
                let prefix = self.text(&value.prefix)?;
                let suffix = self.text(&value.suffix)?;
                self.add(TransferBound::Bytes, 1)?;
                let form = match &value.form {
                    W::Int {
                        negative,
                        magnitude,
                        radix,
                        digits,
                    } => {
                        self.add(TransferBound::Bytes, 13)?;
                        W::Int {
                            negative: *negative,
                            magnitude: self.magnitude(magnitude)?,
                            radix: *radix,
                            digits: *digits,
                        }
                    }
                    W::Float(text) => W::Float(self.text(text)?),
                    W::Digits { negative, digits } => {
                        self.add(TransferBound::Bytes, 1)?;
                        W::Digits {
                            negative: *negative,
                            digits: self.text(digits)?,
                        }
                    }
                    W::Text { value, raw } => {
                        self.add(
                            TransferBound::Bytes,
                            value.len().checked_add(9).ok_or_else(invalid)?,
                        )?;
                        self.add(TransferBound::Payload, value.len())?;
                        self.work(value.len())?;
                        self.allocation::<u8>(value.len())?;
                        W::Text {
                            value: value.clone(),
                            raw: *raw,
                        }
                    }
                };
                L::Affixed(alloc::boxed::Box::new(Affixed {
                    prefix,
                    form,
                    suffix,
                }))
            }
        })
    }

    pub(crate) fn source_type(
        &mut self,
        source: &Type,
    ) -> Result<SourceTypes, TransferError> {
        if self.trusted {
            // A cache entry charges nothing, and its codec refuses a type
            // nested past its bound, so a deeper one is refused here and
            // a recursive clone of a shallower one cannot exhaust the stack.
            return nests_within(source, crate::admission::cache::codec::DEPTH)
                .then(|| SourceTypes(alloc::vec![source.clone()]))
                .ok_or_else(invalid);
        }
        self.reserve_source_type(source)?;
        // The original copier independently reserves graph and work charges.
        crate::admission::producer::Copier {
            meter: Rc::clone(&self.run),
        }
        .source_type(source)
        .map_err(TransferError::from)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive source-type reservation walk"
    )]
    fn reserve_source_type(
        &mut self,
        source: &Type,
    ) -> Result<(), TransferError> {
        let mut pending = Vec::new();
        self.grow(&mut pending, 1)?;
        pending.push((source, 1_usize));
        while let Some((source, depth)) = pending.pop() {
            self.work(1)?;
            self.depth(depth)?;
            // Includes coexisting copier worklists, split buffers and growth.
            self.allocation::<Type>(8)?;
            self.add(TransferBound::Bytes, 1)?;
            let children = match source {
                Type::Unit => 0,
                Type::Var(_) => {
                    self.add(TransferBound::Bytes, 4)?;
                    0
                }
                Type::Number(number) => {
                    let bytes = number
                        .bit_length()
                        .div_ceil(64)
                        .checked_mul(8)
                        .ok_or_else(invalid)?;
                    self.add(
                        TransferBound::Bytes,
                        bytes.checked_add(8).ok_or_else(invalid)?,
                    )?;
                    self.add(TransferBound::Payload, bytes)?;
                    self.allocation::<u8>(bytes)?;
                    0
                }
                Type::Rigid(name) => {
                    self.reserve_text(name)?;
                    0
                }
                Type::Named { name, arguments } => {
                    self.add(TransferBound::Bytes, 1)?;
                    match &name.origin {
                        Origin::Host(name) | Origin::File(name) => {
                            self.reserve_text(name)?;
                        }
                        Origin::Line(_) => self.add(TransferBound::Bytes, 8)?,
                        Origin::This | Origin::Prelude | Origin::Commands => (),
                    }
                    self.reserve_text(&name.name)?;
                    arguments.len()
                }
                Type::Sum(parts)
                | Type::Tuple(parts)
                | Type::Either(parts)
                | Type::Both(parts) => parts.len(),
                Type::Not(_) => 1,
                Type::Array {
                    element: _,
                    length: _,
                }
                | Type::Function {
                    parameter: _,
                    result: _,
                }
                | Type::Limited {
                    name: _,
                    meaning: _,
                } => 2,
            };
            self.payload::<Type>(children)?;
            self.grow(&mut pending, children)?;
            self.allocation::<Type>(children)?;
            self.work(children)?;
            let depth = depth
                .checked_add(1)
                .ok_or_else(|| super::bounded(TransferBound::Depth))?;
            match source {
                Type::Named {
                    name: _,
                    arguments: parts,
                }
                | Type::Sum(parts)
                | Type::Tuple(parts)
                | Type::Either(parts)
                | Type::Both(parts) => {
                    self.add(TransferBound::Bytes, 8)?;
                    pending.extend(parts.iter().map(|part| (part, depth)));
                }
                Type::Not(inner) => pending.push((inner, depth)),
                Type::Array {
                    element: first,
                    length: second,
                }
                | Type::Function {
                    parameter: first,
                    result: second,
                }
                | Type::Limited {
                    name: first,
                    meaning: second,
                } => {
                    pending.push((first, depth));
                    pending.push((second, depth));
                }
                Type::Unit
                | Type::Var(_)
                | Type::Number(_)
                | Type::Rigid(_) => (),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::{
        admission::TransferLimits,
        value::{resource::Values, Value},
    };

    #[test]
    fn a_cache_meter_clones_types_its_codec_can_write() {
        let mut meter = crate::admission::cache::meter().unwrap();
        let mut ty = Type::Unit;
        for depth in 1..=crate::admission::cache::codec::DEPTH + 1 {
            let copied = meter.source_type(&ty);
            if depth <= crate::admission::cache::codec::DEPTH {
                assert_eq!(
                    copied.unwrap().0.as_slice(),
                    [ty.clone()],
                    "depth {depth}"
                );
            } else {
                assert!(copied.is_err(), "depth {depth}");
            }
            ty = Type::Not(alloc::boxed::Box::new(ty));
        }
    }

    #[test]
    fn distinct_container_depth_work_scales_below_quadratic() {
        let work = |count| {
            let value = crate::value::Value::seq(
                (0..count)
                    .map(|_| {
                        crate::value::Value::seq(alloc::vec![
                            crate::value::Value::Int(1)
                        ])
                    })
                    .collect(),
            );
            let mut meter =
                Meter::new(super::super::TransferLimits::default()).unwrap();
            meter.value_depth(&value).unwrap();
            meter.finish().run.work
        };
        let small = work(1000);
        assert!(work(2000) < small * 3);
    }

    #[test]
    fn saved_numeric_equations_pay_content_depth_and_exact_copy_limits() {
        let mut subst = crate::types::Subst::default();
        let var = subst.fresh();
        let mut deep = Type::Rigid("saved numeric atom".into());
        for _ in 0..64 {
            deep = Type::Not(alloc::boxed::Box::new(deep));
        }
        let equation = SourceTypes(alloc::vec![Type::Sum(alloc::vec![
            Type::Var(var),
            Type::Var(var),
            deep,
        ])]);
        assert!(subst
            .unify_using(
                &equation.0[0],
                &Type::Number(crate::token::Magnitude::from(1_u64)),
                &mut crate::types::TypeWork::bounded(&mut |_, _, _| Ok(())),
            )
            .unwrap());
        assert!(subst.bindings().iter().all(Option::is_none));
        assert_eq!(subst.saved_lengths().len(), 1);
        let mut measured = Meter::new(TransferLimits::default()).unwrap();
        let copied = measured.substitution(&subst).unwrap();
        assert_eq!(copied, subst);
        let used = measured.finish();
        assert_eq!(used.depth, 66);
        assert!(used.payload >= "saved numeric atom".len());
        for bound in [
            TransferBound::Bytes,
            TransferBound::Payload,
            TransferBound::Allocations,
            TransferBound::Depth,
        ] {
            for less in [false, true] {
                let mut limits = TransferLimits {
                    bytes: used.bytes,
                    payload: used.payload,
                    allocations: used.allocations,
                    depth: used.depth,
                    ..TransferLimits::default()
                };
                if less {
                    match bound {
                        TransferBound::Bytes => limits.bytes -= 1,
                        TransferBound::Payload => limits.payload -= 1,
                        TransferBound::Allocations => limits.allocations -= 1,
                        TransferBound::Depth => limits.depth -= 1,
                        TransferBound::Roots => unreachable!(),
                    }
                }
                let result = Meter::new(limits)
                    .and_then(|mut meter| meter.substitution(&subst));
                if less {
                    assert!(
                        matches!(result, Err(TransferError::LimitExceeded { bound: actual, .. }) if actual == bound)
                    );
                } else {
                    assert_eq!(result.unwrap(), subst);
                }
            }
        }
    }

    #[test]
    fn shared_value_height_counts_the_longest_alias_path() {
        let shared = Rc::new(alloc::vec![Value::Int(1)]);
        let root = Value::seq(alloc::vec![
            Value::seq(alloc::vec![Value::Seq(Rc::clone(&shared))]),
            Value::Seq(shared)
        ]);
        let mut exact = Meter::new(TransferLimits {
            depth: 4,
            ..TransferLimits::default()
        })
        .unwrap();
        exact.value_depth(&root).unwrap();
        assert_eq!(exact.finish().depth, 4);
        let mut short = Meter::new(TransferLimits {
            depth: 3,
            ..TransferLimits::default()
        })
        .unwrap();
        assert!(matches!(
            short.value_depth(&root),
            Err(TransferError::LimitExceeded {
                bound: TransferBound::Depth,
                ..
            })
        ));
        Values::drain(root);
    }

    #[test]
    fn deep_indexed_patterns_use_the_original_iterative_owner() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let mut pattern = crate::ir::Pattern {
                    span: crate::token::Span::default(),
                    kind: crate::ir::PatternKind::Any,
                };
                for _ in 0..10_000 {
                    pattern = crate::ir::Pattern {
                        span: crate::token::Span::default(),
                        kind: crate::ir::PatternKind::Tag {
                            meaning: 0,
                            payload: alloc::boxed::Box::new(pattern),
                        },
                    };
                }
                let owner =
                    crate::admission::producer::Patterns(alloc::vec![pattern]);
                let mut exact = Meter::new(TransferLimits {
                    depth: 10_001,
                    ..TransferLimits::default()
                })
                .unwrap();
                let copied = exact.pattern(&owner.0[0]).unwrap();
                assert_eq!(exact.finish().depth, 10_001);
                let mut short = Meter::new(TransferLimits {
                    depth: 10_000,
                    ..TransferLimits::default()
                })
                .unwrap();
                assert!(matches!(
                    short.pattern(&owner.0[0]),
                    Err(TransferError::LimitExceeded {
                        bound: TransferBound::Depth,
                        ..
                    })
                ));
                drop(copied);
                drop(owner);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
