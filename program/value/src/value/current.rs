use crate::{
    hir::{self, owned::Forest, Type},
    value::{
        resource::ResourceType,
        typework::{equal, equal_current, materialize, Work},
        Reason, Value,
    },
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    vec,
    vec::Vec,
};

pub fn children<'a>(
    ty: &'a Type,
    nodes: &mut Vec<&'a Type>,
    work: &Work,
) -> Result<(), Reason> {
    children_with(ty, nodes, work, |ty| ty)
}
pub fn children_with<'a, T>(
    ty: &'a Type,
    nodes: &mut Vec<T>,
    work: &Work,
    mut wrap: impl FnMut(&'a Type) -> T,
) -> Result<(), Reason> {
    match ty {
        Type::Meaning { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Packed(arguments)
        | Type::All(arguments)
        | Type::Sum(arguments) => {
            work.pay(u64::try_from(arguments.len()).unwrap_or(u64::MAX))?;
            work.edges(arguments.len())?;
            nodes.extend(arguments.iter().map(&mut wrap));
        }
        Type::Array { element, length } => {
            work.edges(2)?;
            work.pay(2)?;
            nodes.push(wrap(element));
            nodes.push(wrap(length));
        }
        Type::Function { parameter, result } => {
            work.edges(2)?;
            work.pay(2)?;
            nodes.push(wrap(parameter));
            nodes.push(wrap(result));
        }
        Type::Not(inner) => {
            work.edges(1)?;
            work.pay(1)?;
            nodes.push(wrap(inner));
        }
        Type::Unit
        | Type::Number(_)
        | Type::Parameter(_)
        | Type::Session(_) => {}
    }
    Ok(())
}

/// Hidden references are forbidden in data-only admission. Shared immutable DAG
/// allocations are visited once, including captures and partial applications.
pub fn data_only(value: &Value, work: &Work) -> Result<bool, Reason> {
    scan_data_only(value, work, false)
}
pub fn logical_data_only(value: &Value, work: &Work) -> Result<bool, Reason> {
    scan_data_only(value, work, true)
}
fn scan_data_only(
    value: &Value,
    work: &Work,
    logical: bool,
) -> Result<bool, Reason> {
    if work.is_bounded() {
        return crate::value::resource::bounded_data_only(
            value,
            &mut |kind, amount| data_charge(kind, amount, work),
            logical,
        );
    }
    if logical {
        crate::value::resource::logical_data_only(value, &mut |units| {
            work.pay(units)
        })
    } else {
        crate::value::resource::data_only(value, &mut |units| work.pay(units))
    }
}

/// Which allocations hold data only. Each is looked at once, also when many
/// values are asked for one after the other, as `data_only` would not.
#[derive(Default)]
pub struct DataParts(BTreeMap<(u8, usize), bool>);
impl DataParts {
    /// `data_only` of `value`, one unit for each allocation and part that no
    /// earlier value had.
    pub fn data_only(
        &mut self,
        value: &Value,
        work: &Work,
    ) -> Result<bool, Reason> {
        let mut pending = vec![(value, false)];
        while let Some((value, parts_done)) = pending.pop() {
            let Some(identity) = allocation(value) else {
                continue;
            };
            work.nodes(1)?;
            work.pay(1)?;
            if self.0.contains_key(&identity) {
                continue;
            }
            let none: &[Value] = &[];
            let (parts, more) = match value {
                Value::Seq(x) | Value::Tuple(x) => (x.as_slice(), none),
                Value::Record(x) => (x.fields.as_slice(), none),
                Value::Packed(x) if x.association().is_some() => {
                    (core::slice::from_ref(x.value()), none)
                }
                Value::Function(x) => {
                    (x.captures.as_slice(), x.filled.as_slice())
                }
                _ => (none, none),
            };
            let count = work.sum(parts.len(), more.len())?;
            work.edges(count)?;
            work.pay(u64::try_from(count).unwrap_or(u64::MAX))?;
            let mut parts = parts.iter().chain(more);
            if parts_done {
                let data = parts.all(|part| self.known(part));
                self.0.insert(identity, data);
            } else {
                pending.push((value, true));
                pending.extend(parts.map(|part| (part, false)));
            }
        }
        Ok(self.known(value))
    }
    fn known(&self, value: &Value) -> bool {
        allocation(value).map_or_else(
            || !matches!(value, Value::Resource(_)),
            |identity| self.0.get(&identity) == Some(&true),
        )
    }
}

pub fn data_charge(
    kind: crate::value::resource::DataCharge,
    amount: u64,
    work: &Work,
) -> Result<(), Reason> {
    use crate::value::resource::DataCharge;
    let count = usize::try_from(amount).map_err(|_| work.overflow())?;
    match kind {
        DataCharge::Visit => {
            work.nodes(count)?;
            work.pay(amount)
        }
        DataCharge::Edges => {
            work.edges(count)?;
            work.pay(amount)
        }
        DataCharge::Allocation => {
            work.nodes(count)?;
            work.proof(amount)
        }
        DataCharge::PackedEdge => {
            work.edges(count)?;
            work.proof(amount)
        }
        DataCharge::Search => work.proof(amount),
    }
}

#[must_use]
pub fn allocation(value: &Value) -> Option<(u8, usize)> {
    Some(match value {
        Value::Seq(x) => (0, Rc::as_ptr(x) as usize),
        Value::Tuple(x) => (1, Rc::as_ptr(x) as usize),
        Value::Record(x) => (2, Rc::as_ptr(x) as usize),
        Value::Packed(x) => (3, Rc::as_ptr(x) as usize),
        Value::Function(x) => (4, Rc::as_ptr(x) as usize),
        _ => return None,
    })
}

pub fn current(
    ty: &ResourceType,
    tables: &hir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    materialize(&ty.0.root.0[0], &[], &[], tables, work, &mut |index| {
        work.pay(1)?;
        tables
            .resource_cache
            .index(&ty.0.stamps[index])
            .ok_or_else(|| {
                Reason::Host(
                    "resource type belongs to a retired or different context"
                        .into(),
                )
            })
    })
}

impl ResourceType {
    /// This type over the current meanings of `tables`, as the VM reads a
    /// resource value's type, and the units the VM pays for it: at most
    /// `left` when given, where a `Budget` reason stops the copy. An
    /// external engine pays these units to keep the VM's price.
    ///
    /// The reason is a `Host` one when an identity belongs to a retired or
    /// different context.
    ///
    /// # Panics
    /// Never: a copy of one type has one root.
    pub fn current_type(
        &self,
        tables: &hir::Tables,
        left: Option<u64>,
    ) -> (Result<Type, Reason>, u64) {
        let work = Work::new(left);
        let ty = current(self, tables, &work)
            .map(|mut copied| copied.0.pop().expect("current type"));
        (ty, work.spent())
    }
}

/// Capture raw-context syntax bindings without expanding layouts or demanding free slots.
pub fn capture_bindings(
    roots: &[&Type],
    tables: &hir::Tables,
    work: &Work,
) -> Result<Vec<(usize, Rc<()>)>, Reason> {
    work.pay(u64::try_from(roots.len()).unwrap_or(u64::MAX))?;
    let mut pending = roots.to_vec();
    let mut bindings: Vec<(usize, Rc<()>)> = Vec::new();
    while let Some(ty) = pending.pop() {
        work.pay(1)?;
        if let Type::Meaning { index, .. } = ty {
            if tables.meanings.get(*index).is_none() {
                return Err(Reason::Host("invalid packed type".into()));
            }
            work.pay(u64::try_from(bindings.len()).unwrap_or(u64::MAX))?;
            if !bindings.iter().any(|(known, _)| known == index) {
                work.pay(1)?;
                bindings.push((*index, tables.resource_cache.stamp(*index)));
            }
        }
        children(ty, &mut pending, work)?;
    }
    Ok(bindings)
}
pub fn equal_bindings(
    a: &Type,
    a_bindings: &[(usize, Rc<()>)],
    b: &Type,
    b_bindings: &[(usize, Rc<()>)],
    work: &Work,
) -> Result<bool, Reason> {
    let mut failure = None;
    let same = equal(a, b, work, &mut |a, b| {
        if let Err(reason) = work.pay(
            u64::try_from(a_bindings.len() + b_bindings.len())
                .unwrap_or(u64::MAX),
        ) {
            failure = Some(reason);
            return false;
        }
        match (
            a_bindings.iter().find(|(i, _)| *i == a),
            b_bindings.iter().find(|(i, _)| *i == b),
        ) {
            (Some((_, a)), Some((_, b))) => Rc::ptr_eq(a, b),
            _ => false,
        }
    })?;
    if let Some(reason) = failure {
        return Err(reason);
    }
    Ok(same)
}
pub fn packed_type(
    packed: &crate::value::Packed,
    target: bool,
    tables: &hir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    packed_type_by(packed, target, tables, work, &mut |value| {
        data_only(value, work)
    })
}
/// `packed_type`, where `data` tells whether a value is data only.
pub fn packed_type_by(
    packed: &crate::value::Packed,
    target: bool,
    tables: &hir::Tables,
    work: &Work,
    data: &mut impl FnMut(&Value) -> Result<bool, Reason>,
) -> Result<Forest, Reason> {
    let ty = if target {
        packed.target_type()
    } else {
        packed.source_type()
    };
    let proof = if data(packed.value())? {
        None
    } else {
        packed.association()
    };
    materialize(ty, &[], &[], &hir::Tables::default(), work, &mut |index| {
        let current = if let Some(proof) = proof {
            work.pay(
                u64::try_from(proof.bindings.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(1),
            )?;
            let stamp = proof
                .bindings
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, stamp)| stamp)
                .ok_or_else(|| {
                    Reason::Defect("missing packed identity".into())
                })?;
            tables.resource_cache.index(stamp).ok_or_else(|| {
                Reason::Host(
                    "packed type belongs to a retired or different context"
                        .into(),
                )
            })?
        } else {
            index
        };
        if tables.meanings.get(current).is_none() {
            return Err(Reason::Host("invalid packed type".into()));
        }
        Ok(current)
    })
}
pub fn packed_link(
    outer: &crate::value::Packed,
    inner: &crate::value::Packed,
    work: &Work,
) -> Result<bool, Reason> {
    packed_link_by(outer, inner, work, &mut |value| data_only(value, work))
}
fn packed_link_by(
    outer: &crate::value::Packed,
    inner: &crate::value::Packed,
    work: &Work,
    data: &mut impl FnMut(&Value) -> Result<bool, Reason>,
) -> Result<bool, Reason> {
    if data(outer.value())? {
        return equal_current(outer.source_type(), inner.target_type(), work);
    }
    match (outer.association(), inner.association()) {
        (Some(a), Some(b)) => equal_bindings(
            outer.source_type(),
            &a.bindings,
            inner.target_type(),
            &b.bindings,
            work,
        ),
        _ => equal_current(outer.source_type(), inner.target_type(), work),
    }
}
/// `Machine::pack` after its types: `roots` holds the substituted source
/// and target. Only `capture_bindings` stamps the association.
pub fn pack(
    mut roots: Forest,
    value: Value,
    tables: &hir::Tables,
    work: &Work,
) -> Result<crate::value::Packed, Reason> {
    let bindings = capture_bindings(&[&roots.0[0], &roots.0[1]], tables, work)?;
    validate_current(&value, tables, work)?;
    if let Value::Packed(inner) = &value {
        if !source_link(&roots.0[0], &bindings, inner, work)? {
            return Err(Reason::Host("packed layers do not agree".into()));
        }
    }
    work.pay(3)?;
    let target = roots.0.pop().expect("target");
    let source = roots.0.pop().expect("source");
    Ok(crate::value::Packed::checked(
        source, target, value, bindings,
    ))
}

impl crate::value::Packed {
    /// The VM's `Pack` after its types are substituted: binds each meaning
    /// `source` and `target` name to its current identity in `tables`,
    /// validates every resource in `value` against `tables`, and requires
    /// an inner pack to link to `source`. Spends at most `left` units
    /// (unbounded when `None`); returns the units spent, the VM's price.
    ///
    /// `Host` reports a foreign resource, an unknown type or an inner
    /// pack whose target differs from the requested source. Exhausting
    /// `left` gives `Budget`.
    ///
    /// # Panics
    /// Never: the pack holds the two roots it was given.
    pub fn pack_current(
        source: Type,
        target: Type,
        value: Value,
        tables: &hir::Tables,
        left: Option<u64>,
    ) -> (Result<Self, Reason>, u64) {
        let work = Work::new(left);
        let packed = pack(Forest(vec![source, target]), value, tables, &work);
        (packed, work.spent())
    }

    /// The VM's `packed_type`: the source (`target == false`) or target
    /// type read back over `tables` through this pack's association, and
    /// the units the VM pays for it, at most `left` when given.
    ///
    /// The reason is a `Host` one when an identity belongs to a retired or
    /// different context.
    ///
    /// # Panics
    /// Never: a copy of one type has one root.
    pub fn current_type(
        &self,
        target: bool,
        tables: &hir::Tables,
        left: Option<u64>,
    ) -> (Result<Type, Reason>, u64) {
        let work = Work::new(left);
        let ty = packed_type(self, target, tables, &work)
            .map(|mut copied| copied.0.pop().expect("packed type"));
        (ty, work.spent())
    }

    /// The VM's `packed_link`: whether this (outer) pack's source equals
    /// `inner`'s target under both packs' associations, and the units the
    /// VM pays for it, at most `left` when given.
    pub fn links(
        &self,
        inner: &Self,
        left: Option<u64>,
    ) -> (Result<bool, Reason>, u64) {
        let work = Work::new(left);
        let linked = packed_link(self, inner, &work);
        (linked, work.spent())
    }
}

pub fn validate_current(
    value: &Value,
    tables: &hir::Tables,
    work: &Work,
) -> Result<(), Reason> {
    validate_by(value, tables, work, &mut |value| data_only(value, work))
}
/// `validate_current`, where `data` tells whether a value is data only.
pub fn validate_by(
    value: &Value,
    tables: &hir::Tables,
    work: &Work,
    data: &mut impl FnMut(&Value) -> Result<bool, Reason>,
) -> Result<(), Reason> {
    if data(value)? {
        return Ok(());
    }
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        work.pay(1)?;
        if allocation(value).is_some_and(|key| !seen.insert(key)) {
            continue;
        }
        match value {
            Value::Resource(reference) => {
                drop(current(reference.resource_type(), tables, work)?);
            }
            Value::Packed(packed) => {
                if packed.association().is_some() {
                    drop(packed_type_by(packed, false, tables, work, data)?);
                    drop(packed_type_by(packed, true, tables, work, data)?);
                }
                if let Value::Packed(inner) = packed.value() {
                    if !packed_link_by(packed, inner, work, data)? {
                        return Err(Reason::Host(
                            "packed layers do not agree".into(),
                        ));
                    }
                }
                pending.push(packed.value());
            }
            Value::Seq(x) | Value::Tuple(x) => {
                work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                pending.extend(x.iter());
            }
            Value::Record(x) => {
                work.pay(u64::try_from(x.fields.len()).unwrap_or(u64::MAX))?;
                pending.extend(&x.fields);
            }
            Value::Function(x) => {
                work.pay(
                    u64::try_from(x.captures.len() + x.filled.len())
                        .unwrap_or(u64::MAX),
                )?;
                pending.extend(&x.captures);
                pending.extend(&x.filled);
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn source_link(
    source: &Type,
    bindings: &[(usize, Rc<()>)],
    inner: &crate::value::Packed,
    work: &Work,
) -> Result<bool, Reason> {
    if data_only(inner.value(), work)? {
        return equal_current(source, inner.target_type(), work);
    }
    let Some(proof) = inner.association() else {
        return Ok(false);
    };
    equal_bindings(source, bindings, inner.target_type(), &proof.bindings, work)
}
