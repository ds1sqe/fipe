//! Opaque Host references. These types prove checked language identity only;
//! liveness, grants, payloads and closing remain the Host's responsibility.
mod catalogue;

use crate::{
    hir::{self, owned::Forest, Type},
    value::Value,
};
use alloc::{rc::Rc, vec::Vec};
use core::fmt;

/// Iteratively release only last-owned value containers; shared aliases stay intact.
#[derive(Default)]
#[doc(hidden)]
pub struct Values(pub Vec<Value>);
impl Values {
    pub fn take(&mut self, index: usize) -> Value {
        core::mem::replace(&mut self.0[index], Value::Unit)
    }
    pub fn drain(value: Value) {
        Self::default().release(value);
    }
    /// Drain a final container field without cloning any strong alias.
    pub fn shared(values: &mut Rc<Vec<Value>>) {
        if Rc::strong_count(values) == 1 {
            // make_mut only detaches Weak pointers here; the Vec is moved, not cloned.
            drop(Self(core::mem::take(Rc::make_mut(values))));
        } else {
            // Release this strong alias now: a later field may own its other alias.
            drop(core::mem::replace(values, Rc::new(Vec::new())));
        }
    }
    fn append(&mut self, mut values: Vec<Value>) {
        // Values without parts go in place, which is cheaper than one by one.
        if !values.iter().any(Value::has_parts) {
            return;
        }
        if self.0.is_empty() {
            self.0 = values;
        } else {
            self.0.append(&mut values);
        }
    }
    /// Let one value go; what only it held joins the list.
    fn release(&mut self, value: Value) {
        match value {
            Value::Seq(values) | Value::Tuple(values) => {
                if let Ok(values) = Rc::try_unwrap(values) {
                    self.append(values);
                }
            }
            Value::Record(record) => {
                if let Ok(mut record) = Rc::try_unwrap(record) {
                    self.append(core::mem::take(&mut record.fields));
                }
            }
            Value::Function(closure) => {
                if let Ok(mut closure) = Rc::try_unwrap(closure) {
                    drop(Forest(core::mem::take(&mut closure.meanings)));
                    self.append(core::mem::take(&mut closure.filled));
                    self.append(core::mem::take(&mut closure.captures));
                }
            }
            Value::Packed(packed) => {
                if let Ok(mut packed) = Rc::try_unwrap(packed) {
                    self.0.push(core::mem::replace(
                        &mut packed.value,
                        Value::Unit,
                    ));
                }
            }
            Value::Unit
            | Value::Resource(_)
            | Value::Int(_)
            | Value::Big(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Text(_)
            | Value::Meaning(_) => (),
        }
    }
}
impl Drop for Values {
    fn drop(&mut self) {
        while let Some(value) = self.0.pop() {
            self.release(value);
        }
    }
}

/// A Host issuer identity. Cloning preserves the issuer; `new` creates another.
#[derive(Clone)]
pub struct ResourceDomain(Rc<()>);
impl ResourceDomain {
    #[must_use]
    pub fn new() -> Self {
        Self(Rc::new(()))
    }
    /// Wrap an already authorized Host entry. This does not acquire or validate it.
    #[must_use]
    pub fn issue(&self, ty: &ResourceType, key: Rc<[u8]>) -> Value {
        Value::Resource(Rc::new(ResourceRef {
            domain: self.clone(),
            ty: ty.clone(),
            key,
        }))
    }
}
impl Default for ResourceDomain {
    fn default() -> Self {
        Self::new()
    }
}
impl PartialEq for ResourceDomain {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ResourceDomain {}
impl fmt::Debug for ResourceDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<resource>")
    }
}

/// An exact checked resource type, independent of later table mutation.
#[derive(Clone)]
pub struct ResourceType(#[doc(hidden)] pub Rc<Descriptor>);
/// A pointer-like reference whose hidden entry key is interpreted only by its Host.
#[derive(Clone, PartialEq, Eq)]
pub struct ResourceRef {
    domain: ResourceDomain,
    ty: ResourceType,
    key: Rc<[u8]>,
}
impl ResourceRef {
    #[must_use]
    pub const fn domain(&self) -> &ResourceDomain {
        &self.domain
    }
    #[must_use]
    pub const fn resource_type(&self) -> &ResourceType {
        &self.ty
    }
    #[must_use]
    pub fn key(&self) -> &[u8] {
        &self.key
    }
}
impl fmt::Debug for ResourceRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<resource>")
    }
}
impl fmt::Debug for ResourceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<resource>")
    }
}

/// One explicit position in a pending result's frozen structural type.
/// Ordinals belong to that result schema, not payloads or portable identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceStep {
    Tuple(usize),
    Field {
        constructor: usize,
        field: usize,
    },
    /// The homogeneous type element, not an instance index.
    Element,
    Packed(usize),
}

/// Why a checked resource witness cannot be obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceError {
    NotFound,
    Ambiguous,
    NotResource,
    NotMonomorphic,
    NoPendingCall,
    NotResourceResult,
    NonConcrete,
    InvalidPath { step: usize },
    Budget,
}
#[deny(clippy::wildcard_enum_match_arm)]
impl fmt::Display for ResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::InvalidPath { step } = self {
            return write!(f, "invalid resource result path at step {step}");
        }
        f.write_str(match self {
            Self::NotFound => "resource type not found",
            Self::Ambiguous => "ambiguous resource type",
            Self::NotResource => "type is not a resource",
            Self::NotMonomorphic => "resource type requires arguments",
            Self::NoPendingCall => "no pending Host call",
            Self::NotResourceResult => "result is not a direct resource",
            Self::NonConcrete => "resource identity is not concrete",
            Self::Budget => {
                "resource result projection exceeded the run budget"
            }
            Self::InvalidPath { .. } => unreachable!("handled above"),
        })
    }
}
impl core::error::Error for ResourceError {}
#[doc(hidden)]
pub struct Descriptor {
    pub root: Forest,
    pub stamps: Vec<Rc<()>>,
}
impl ResourceType {
    /// Find an already materialized, marked, zero-parameter checked type
    /// of the module labelled `namespace`. The entry is never that
    /// module, whatever its label: ask [`Self::registered_in_entry`].
    ///
    /// # Errors
    /// Returns a located lookup/classification error; unused declarations may not
    /// yet have a materialized meaning and return `NotFound`.
    ///
    /// ```
    /// use fipe_hir::hir::{Meaning, Tables};
    /// use fipe_value::value::resource::ResourceType;
    /// let meaning = |namespace| Meaning {
    ///     resource: true,
    ///     parameter_kinds: vec![],
    ///     label: "Rd".into(),
    ///     namespace,
    ///     parameters: vec![],
    ///     constructors: vec![],
    /// };
    /// // The entry (0) and a host module (1) are both labelled `main`.
    /// let tables = Tables {
    ///     namespaces: vec!["main".into(), "main".into()],
    ///     entry_namespace: Some(0),
    ///     meanings: vec![meaning(0), meaning(1)],
    ///     ..Tables::default()
    /// };
    /// assert!(ResourceType::registered(&tables, "main", "Rd").is_ok());
    /// ```
    pub fn registered(
        tables: &hir::Tables,
        namespace: &str,
        name: &str,
    ) -> Result<Self, ResourceError> {
        Self::find(tables, name, |index| {
            !tables.is_entry_namespace(index)
                && tables
                    .namespaces
                    .get(index)
                    .is_some_and(|known| known == namespace)
        })
    }

    /// Find an already materialized, marked, zero-parameter checked type
    /// the entry declares, by the entry's mark. A host or file module
    /// labelled `main` does not make the answer `Ambiguous`.
    ///
    /// # Errors
    /// As [`Self::registered`].
    ///
    /// ```
    /// use fipe_hir::hir::{Meaning, Tables};
    /// use fipe_value::value::resource::ResourceType;
    /// let meaning = |namespace| Meaning {
    ///     resource: true,
    ///     parameter_kinds: vec![],
    ///     label: "Rd".into(),
    ///     namespace,
    ///     parameters: vec![],
    ///     constructors: vec![],
    /// };
    /// let tables = Tables {
    ///     namespaces: vec!["main".into(), "main".into()],
    ///     entry_namespace: Some(0),
    ///     meanings: vec![meaning(0), meaning(1)],
    ///     ..Tables::default()
    /// };
    /// let entry = ResourceType::registered_in_entry(&tables, "Rd").unwrap();
    /// let host = ResourceType::registered(&tables, "main", "Rd").unwrap();
    /// assert_ne!(entry, host);
    /// ```
    pub fn registered_in_entry(
        tables: &hir::Tables,
        name: &str,
    ) -> Result<Self, ResourceError> {
        Self::find(tables, name, |index| tables.is_entry_namespace(index))
    }

    fn find(
        tables: &hir::Tables,
        name: &str,
        wanted: impl Fn(usize) -> bool,
    ) -> Result<Self, ResourceError> {
        let mut found =
            tables.meanings.iter().enumerate().filter(|(_, meaning)| {
                meaning.label == name && wanted(meaning.namespace)
            });
        let Some((index, meaning)) = found.next() else {
            return Err(ResourceError::NotFound);
        };
        if found.next().is_some() {
            return Err(ResourceError::Ambiguous);
        }
        if !meaning.resource {
            return Err(ResourceError::NotResource);
        }
        if !meaning.parameters.is_empty() {
            return Err(ResourceError::NotMonomorphic);
        }
        Ok(Self(Rc::new(Descriptor {
            root: Forest(alloc::vec![Type::Meaning {
                index: 0,
                arguments: Vec::new()
            }]),
            stamps: alloc::vec![tables.resource_cache.stamp(index)],
        })))
    }
}
impl PartialEq for ResourceType {
    fn eq(&self, other: &Self) -> bool {
        let left_descriptor = &self.0;
        let right_descriptor = &other.0;
        let mut work = alloc::vec![(
            &left_descriptor.root.0[0],
            &right_descriptor.root.0[0]
        )];
        while let Some((left, right)) = work.pop() {
            match (left, right) {
                (
                    Type::Meaning {
                        index: left_index,
                        arguments: left,
                    },
                    Type::Meaning {
                        index: right_index,
                        arguments: right,
                    },
                ) => {
                    if !Rc::ptr_eq(
                        &left_descriptor.stamps[*left_index],
                        &right_descriptor.stamps[*right_index],
                    ) || left.len() != right.len()
                    {
                        return false;
                    }
                    work.extend(left.iter().zip(right));
                }
                (Type::Tuple(left), Type::Tuple(right))
                | (Type::Packed(left), Type::Packed(right))
                | (Type::All(left), Type::All(right))
                | (Type::Sum(left), Type::Sum(right)) => {
                    if left.len() != right.len() {
                        return false;
                    }
                    work.extend(left.iter().zip(right));
                }
                (
                    Type::Array {
                        element: left,
                        length: left_tail,
                    },
                    Type::Array {
                        element: right,
                        length: right_tail,
                    },
                )
                | (
                    Type::Function {
                        parameter: left,
                        result: left_tail,
                    },
                    Type::Function {
                        parameter: right,
                        result: right_tail,
                    },
                ) => {
                    work.push((left, right));
                    work.push((left_tail, right_tail));
                }
                (Type::Not(left), Type::Not(right)) => work.push((left, right)),
                (Type::Unit, Type::Unit) => {}
                (Type::Number(left), Type::Number(right)) if left == right => {}
                _ => return false,
            }
        }
        true
    }
}
impl Eq for ResourceType {}

/// Borrowed memo traversal, shared by trusted data construction and VM admission.
#[doc(hidden)]
pub fn data_only<E>(
    value: &Value,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    scan_data(value, pay, false)
}

/// Logical Host data-admission work does not depend on private Pack evidence.
pub(crate) fn logical_data_only<E>(
    value: &Value,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<bool, E> {
    scan_data(value, pay, true)
}

#[derive(Clone, Copy)]
#[doc(hidden)]
pub enum DataCharge {
    Visit,
    Allocation,
    Edges,
    Search,
    PackedEdge,
}

fn scan_data<E>(
    value: &Value,
    pay: &mut impl FnMut(u64) -> Result<(), E>,
    logical: bool,
) -> Result<bool, E> {
    scan_data_mode(
        value,
        &mut |kind, amount| match kind {
            DataCharge::Visit | DataCharge::Edges => pay(amount),
            DataCharge::Allocation
            | DataCharge::Search
            | DataCharge::PackedEdge => Ok(()),
        },
        logical,
        false,
    )
}

/// The same structural scan with explicit accounting before visited/queue growth.
/// Bounded visits use scalar allocation keys and paid lookups, never Value Eq.
#[doc(hidden)]
pub fn bounded_data_only<E>(
    value: &Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
) -> Result<bool, E> {
    scan_data_mode(value, charge, logical, true)
}

fn scan_data_mode<E>(
    value: &Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
    bounded: bool,
) -> Result<bool, E> {
    scan_values(value, charge, logical, bounded, &mut |value| {
        Ok(!matches!(value, Value::Resource(_)))
    })
}

/// Whether `value` is no NaN and no infinity.
#[doc(hidden)]
#[must_use]
pub const fn finite(value: &Value) -> bool {
    match value {
        Value::F32(n) => n.is_finite(),
        Value::F64(n) => n.is_finite(),
        _ => true,
    }
}

/// `bounded_data_only` for a value from a host: the same walk, which also
/// ends at a NaN or an infinity.
#[doc(hidden)]
pub fn finite_data_only<E>(
    value: &Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
    bounded: bool,
) -> Result<bool, E> {
    scan_values(value, charge, logical, bounded, &mut |value| {
        Ok(!matches!(value, Value::Resource(_)) && finite(value))
    })
}

/// Visit transparent Core values, including Packed payloads and closure fields.
/// Native resource payloads remain opaque. This shares the data-domain worklist.
#[doc(hidden)]
pub fn bounded_values<'a, E>(
    value: &'a Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    visit: &mut impl FnMut(&'a Value) -> Result<(), E>,
) -> Result<(), E> {
    scan_values(value, charge, true, true, &mut |value| {
        visit(value)?;
        Ok(true)
    })
    .map(|_| ())
}

fn scan_values<'a, E>(
    value: &'a Value,
    charge: &mut impl FnMut(DataCharge, u64) -> Result<(), E>,
    logical: bool,
    bounded: bool,
    visit: &mut impl FnMut(&'a Value) -> Result<bool, E>,
) -> Result<bool, E> {
    if bounded {
        charge(DataCharge::Edges, 1)?;
    }
    let mut pending = alloc::vec![value];
    let mut seen = alloc::collections::BTreeSet::new();
    while let Some(value) = pending.pop() {
        charge(DataCharge::Visit, 1)?;
        let identity = match value {
            Value::Seq(x) => Some((0, Rc::as_ptr(x) as usize)),
            Value::Tuple(x) => Some((1, Rc::as_ptr(x) as usize)),
            Value::Record(x) => Some((2, Rc::as_ptr(x) as usize)),
            Value::Packed(x) => Some((3, Rc::as_ptr(x) as usize)),
            Value::Function(x) => Some((4, Rc::as_ptr(x) as usize)),
            _ => None,
        };
        if let Some(identity) = identity {
            if bounded {
                charge(DataCharge::Search, 1)?;
                if seen.contains(&identity) {
                    continue;
                }
                charge(DataCharge::Allocation, 1)?;
            }
            if !seen.insert(identity) {
                continue;
            }
        }
        if !visit(value)? {
            return Ok(false);
        }
        match value {
            Value::Seq(x) | Value::Tuple(x) => {
                charge(
                    DataCharge::Edges,
                    u64::try_from(x.len()).unwrap_or(u64::MAX),
                )?;
                pending.extend(x.iter());
            }
            Value::Record(x) => {
                charge(
                    DataCharge::Edges,
                    u64::try_from(x.fields.len()).unwrap_or(u64::MAX),
                )?;
                pending.extend(&x.fields);
            }
            Value::Packed(x) if logical || x.association().is_some() => {
                charge(DataCharge::PackedEdge, 1)?;
                pending.push(x.value());
            }
            Value::Function(x) => {
                charge(
                    DataCharge::Edges,
                    u64::try_from(
                        x.captures.len().saturating_add(x.filled.len()),
                    )
                    .unwrap_or(u64::MAX),
                )?;
                pending.extend(&x.captures);
                pending.extend(&x.filled);
            }
            _ => {}
        }
    }
    Ok(true)
}

#[cfg(test)]
#[path = "resource_logical_data_tests.rs"]
mod logical_data_tests;

#[cfg(test)]
#[path = "resource_value_owner_tests.rs"]
mod value_owner_tests;
