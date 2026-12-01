//! Frozen Host admission and charged resource type work.
use crate::{
    ir::{self, Type},
    value::{
        resource::{
            Descriptor, Forest, ResourceError, ResourceStep, ResourceType,
        },
        Reason,
    },
};
use alloc::{boxed::Box, rc::Rc, vec, vec::Vec};
use core::cell::Cell;

pub(super) struct Work {
    left: Cell<Option<u64>>,
    spent: Cell<u64>,
    admission: Option<Rc<crate::admission::RunMeter>>,
    ordinary_resources: bool,
}
impl Work {
    pub(super) const fn new(left: Option<u64>) -> Self {
        Self {
            left: Cell::new(left),
            spent: Cell::new(0),
            admission: None,
            ordinary_resources: false,
        }
    }
    pub(super) const fn bounded(meter: Rc<crate::admission::RunMeter>) -> Self {
        Self::bounded_with_left(meter, None)
    }
    pub(super) const fn bounded_with_left(
        meter: Rc<crate::admission::RunMeter>,
        left: Option<u64>,
    ) -> Self {
        Self {
            left: Cell::new(left),
            spent: Cell::new(0),
            admission: Some(meter),
            ordinary_resources: false,
        }
    }
    pub(super) const fn with_pricing(mut self, ordinary: bool) -> Self {
        self.ordinary_resources = ordinary;
        self
    }
    pub(super) const fn charges_resources(&self, tables: &ir::Tables) -> bool {
        tables.has_resources && !self.ordinary_resources
    }
    pub(super) fn render(
        &self,
        value: &crate::value::Value,
        tables: &ir::Tables,
    ) -> Result<alloc::string::String, Reason> {
        if !self.is_bounded() {
            return Ok(crate::value::structural::show(value, tables));
        }
        crate::value::structural::show_with(value, tables, &mut |amount| {
            self.nodes(amount.nodes)?;
            self.edges(amount.edges)?;
            self.proof(amount.work)
        })
    }
    pub(super) const fn is_bounded(&self) -> bool {
        self.admission.is_some()
    }
    /// Proof quotas are shared, while original VM fuel remains independent.
    pub(super) fn independent(&self) -> Self {
        self.admission
            .as_ref()
            .map_or_else(
                || Self::new(None),
                |meter| Self::bounded(Rc::clone(meter)),
            )
            .with_pricing(self.ordinary_resources)
    }
    pub(super) fn proof(&self, units: u64) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.work(units).map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub(super) fn overflow(&self) -> Reason {
        if let Some(meter) = &self.admission {
            meter.refuse(crate::admission::RunBound::Work);
        }
        Reason::Budget
    }
    pub(super) fn sum(
        &self,
        left: usize,
        right: usize,
    ) -> Result<usize, Reason> {
        left.checked_add(right).ok_or_else(|| self.overflow())
    }
    pub(super) fn product(
        &self,
        left: usize,
        right: usize,
    ) -> Result<usize, Reason> {
        left.checked_mul(right).ok_or_else(|| self.overflow())
    }
    /// Allocation slots and copies contribute work as in nodes/edges.
    pub(super) fn allocation(
        &self,
        nodes: usize,
        edges: usize,
        work: usize,
    ) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            let work = u64::try_from(self.sum(self.sum(nodes, edges)?, work)?)
                .map_err(|_| self.overflow())?;
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    members: 0,
                })
                .map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub(super) fn nodes(&self, nodes: usize) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.nodes(nodes).map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub(super) fn edges(&self, edges: usize) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.edges(edges).map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub(super) fn pay(&self, units: u64) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.work(units).map_err(|_| Reason::Budget)?;
        }
        if let Some(left) = self.left.get() {
            if left < units {
                self.spent.set(self.spent.get().saturating_add(left));
                self.left.set(Some(0));
                return Err(Reason::Budget);
            }
            self.left.set(Some(left - units));
        }
        self.spent.set(self.spent.get().saturating_add(units));
        Ok(())
    }
    /// Layout reservations affect only a transfer meter, never ordinary fuel.
    pub(super) fn transfer_alloc<T>(&self, count: usize) -> Result<(), Reason> {
        if let Some(meter) =
            self.admission.as_ref().filter(|meter| meter.is_transfer())
        {
            #[cfg(test)]
            meter.record_transfer_layout();
            meter
                .transfer_allocation::<T>(count)
                .map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub(super) fn transfer_vec<T>(&self, count: usize) -> Result<(), Reason> {
        if !self
            .admission
            .as_ref()
            .is_some_and(|meter| meter.is_transfer())
        {
            return Ok(());
        }
        if count != 0 {
            let minimum = if core::mem::size_of::<T>() == 1 { 8 } else { 4 };
            self.transfer_alloc::<T>(
                count
                    .checked_mul(4)
                    .ok_or_else(|| self.overflow())?
                    .max(minimum),
            )?;
        }
        Ok(())
    }
    pub(super) fn layout_nodes(&self, count: usize) -> Result<(), Reason> {
        self.admission
            .as_ref()
            .filter(|meter| meter.is_transfer())
            .map_or_else(
                || self.nodes(count),
                |meter| {
                    meter
                        .transfer_charge(crate::admission::Charges {
                            nodes: count,
                            work: u64::try_from(count).unwrap_or(u64::MAX),
                            ..crate::admission::Charges::default()
                        })
                        .map_err(|_| Reason::Budget)
                },
            )
    }
    pub(super) fn layout_edges(&self, count: usize) -> Result<(), Reason> {
        self.admission
            .as_ref()
            .filter(|meter| meter.is_transfer())
            .map_or_else(
                || self.edges(count),
                |meter| {
                    meter
                        .transfer_charge(crate::admission::Charges {
                            edges: count,
                            work: u64::try_from(count).unwrap_or(u64::MAX),
                            ..crate::admission::Charges::default()
                        })
                        .map_err(|_| Reason::Budget)
                },
            )
    }
    pub(super) fn layout_pay(&self, units: u64) -> Result<(), Reason> {
        let Some(meter) =
            self.admission.as_ref().filter(|meter| meter.is_transfer())
        else {
            return self.pay(units);
        };
        meter
            .transfer_charge(crate::admission::Charges {
                work: units,
                ..crate::admission::Charges::default()
            })
            .map_err(|_| Reason::Budget)?;
        if let Some(left) = self.left.get() {
            if left < units {
                self.spent.set(self.spent.get().saturating_add(left));
                self.left.set(Some(0));
                return Err(Reason::Budget);
            }
            self.left.set(Some(left - units));
        }
        self.spent.set(self.spent.get().saturating_add(units));
        Ok(())
    }
    pub(super) const fn spent(&self) -> u64 {
        self.spent.get()
    }
}
#[derive(Clone, Copy)]
enum Shape {
    Meaning(usize),
    Tuple,
    Packed,
    All,
    Sum,
    Array,
    Function,
    Not,
}
enum Copy<'a> {
    Read(&'a Type, bool),
    Finish(Shape, usize),
}

/// Copy/substitute without recursive expansion, keeping every partial tree guarded.
/// The mapper translates nominal indices, permitting frozen local stamp indices.
pub(super) fn materialize(
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    tables: &ir::Tables,
    work: &Work,
    map: &mut impl FnMut(usize) -> Result<usize, Reason>,
) -> Result<Forest, Reason> {
    work.layout_pay(u64::try_from(parameters.len()).unwrap_or(u64::MAX))?;
    work.layout_edges(parameters.len())?;
    work.transfer_vec::<(usize, &Type)>(parameters.len())?;
    let bindings: Vec<_> =
        parameters.iter().copied().zip(arguments.iter()).collect();
    materialize_bound(ty, &bindings, tables, work, true, map)
}
fn materialize_bound<'a>(
    ty: &'a Type,
    bindings: &[(usize, &'a Type)],
    tables: &'a ir::Tables,
    work: &Work,
    sessions: bool,
    map: &mut impl FnMut(usize) -> Result<usize, Reason>,
) -> Result<Forest, Reason> {
    work.layout_edges(1)?;
    work.transfer_alloc::<Copy<'_>>(1)?;
    let mut jobs = vec![Copy::Read(ty, true)];
    let mut done = Forest::default();
    while let Some(job) = jobs.pop() {
        work.layout_pay(1)?;
        match job {
            Copy::Read(ty, substitute) => {
                work.layout_nodes(1)?;
                read_type(
                    ty,
                    substitute,
                    (bindings, tables),
                    sessions,
                    work,
                    map,
                    (&mut jobs, &mut done),
                )?;
            }
            Copy::Finish(shape, count) => {
                finish_type(shape, count, &mut done, work)?;
            }
        }
    }
    Ok(done)
}

/// The creator's exact parameter associations, retained without owning predicate trees.
pub(super) type Witnesses = Rc<[(usize, Rc<crate::value::Meaning>)]>;

pub(super) fn capture_predicate(
    predicate: &ir::Predicate,
    entry: bool,
    hidden: &[usize],
    meanings: &[Type],
    tables: &ir::Tables,
    work: &Work,
) -> Result<Witnesses, Reason> {
    enum Job<'a> {
        Predicate(&'a ir::Predicate, bool),
        Type(&'a Type),
    }
    work.pay(1)?;
    let mut jobs = vec![Job::Predicate(predicate, entry)];
    let mut captured: Vec<(usize, Rc<crate::value::Meaning>)> = Vec::new();
    while let Some(job) = jobs.pop() {
        work.pay(1)?;
        match job {
            Job::Predicate(predicate, true) => {
                if let ir::Predicate::Function { parameter, result } = predicate
                {
                    work.pay(2)?;
                    jobs.push(Job::Predicate(result, true));
                    jobs.push(Job::Predicate(
                        parameter,
                        matches!(
                            parameter.as_ref(),
                            ir::Predicate::Function { .. }
                        ),
                    ));
                }
            }
            Job::Predicate(predicate, false) => match predicate {
                ir::Predicate::All(parts) | ir::Predicate::Any(parts) => {
                    work.pay(u64::try_from(parts.len()).unwrap_or(u64::MAX))?;
                    jobs.extend(
                        parts
                            .iter()
                            .rev()
                            .map(|part| Job::Predicate(part, false)),
                    );
                }
                ir::Predicate::Not(inner) => {
                    work.pay(1)?;
                    jobs.push(Job::Predicate(inner, false));
                }
                ir::Predicate::Test { meanings, .. } => {
                    work.pay(
                        u64::try_from(meanings.len()).unwrap_or(u64::MAX),
                    )?;
                    jobs.extend(meanings.iter().rev().map(Job::Type));
                }
                ir::Predicate::Function { .. }
                | ir::Predicate::Nonzero { .. } => {}
            },
            Job::Type(ty) => match ty {
                Type::Parameter(parameter) => {
                    capture_parameter(
                        *parameter,
                        hidden,
                        meanings,
                        tables,
                        work,
                        &mut captured,
                    )?;
                }
                Type::Meaning { arguments, .. }
                | Type::Tuple(arguments)
                | Type::Packed(arguments)
                | Type::All(arguments)
                | Type::Sum(arguments) => {
                    work.pay(
                        u64::try_from(arguments.len()).unwrap_or(u64::MAX),
                    )?;
                    jobs.extend(arguments.iter().rev().map(Job::Type));
                }
                Type::Array { element, length } => {
                    work.pay(2)?;
                    jobs.push(Job::Type(length));
                    jobs.push(Job::Type(element));
                }
                Type::Function { parameter, result } => {
                    work.pay(2)?;
                    jobs.push(Job::Type(result));
                    jobs.push(Job::Type(parameter));
                }
                Type::Not(inner) => {
                    work.pay(1)?;
                    jobs.push(Job::Type(inner));
                }
                Type::Unit | Type::Session(_) | Type::Number(_) => {}
            },
        }
    }
    work.pay(
        u64::try_from(captured.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1),
    )?;
    Ok(Rc::from(captured))
}

fn capture_parameter(
    parameter: usize,
    hidden: &[usize],
    meanings: &[Type],
    tables: &ir::Tables,
    work: &Work,
    captured: &mut Vec<(usize, Rc<crate::value::Meaning>)>,
) -> Result<(), Reason> {
    work.pay(u64::try_from(captured.len()).unwrap_or(u64::MAX))?;
    if captured.iter().any(|(id, _)| *id == parameter) {
        return Ok(());
    }
    work.pay(u64::try_from(hidden.len()).unwrap_or(u64::MAX))?;
    let actual = hidden
        .iter()
        .position(|id| *id == parameter)
        .and_then(|index| meanings.get(index))
        .ok_or_else(|| Reason::Host("missing predicate witness".into()))?;
    work.pay(1)?;
    let mut copied = materialize(actual, &[], &[], tables, work, &mut Ok)?;
    work.pay(1)?;
    let actual = copied.0.pop().expect("one captured witness");
    captured.push((parameter, Rc::new(crate::value::Meaning::new(actual))));
    Ok(())
}

pub(super) fn predicate_meanings(
    arguments: &[Type],
    witnesses: &Witnesses,
    tables: &ir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    work.pay(u64::try_from(arguments.len()).unwrap_or(u64::MAX))?;
    let mut result = Forest::default();
    let mut bindings = Vec::new();
    for argument in arguments {
        work.pay(u64::try_from(witnesses.len()).unwrap_or(u64::MAX))?;
        if bindings.is_empty() {
            work.edges(witnesses.len())?;
            bindings.extend(
                witnesses
                    .iter()
                    .map(|(id, meaning)| (*id, meaning.as_type())),
            );
        }
        let mut copied = materialize_bound(
            argument, &bindings, tables, work, true, &mut Ok,
        )?;
        result.0.append(&mut copied.0);
    }
    Ok(result)
}

fn fixed_session<'a>(
    ty: &'a Type,
    tables: &'a ir::Tables,
    work: &Work,
) -> Result<&'a Type, Reason> {
    let mut next = ty;
    let mut seen = Vec::new();
    while let Type::Session(index) = next {
        work.layout_pay(
            u64::try_from(seen.len())
                .unwrap_or(u64::MAX)
                .saturating_add(1),
        )?;
        if seen.contains(index) {
            work.transfer_alloc::<u8>(32)?;
            return Err(Reason::Host("nonconcrete resource identity".into()));
        }
        work.transfer_vec::<usize>(1)?;
        seen.push(*index);
        if let Some(Some(fixed)) = tables.session_meanings.get(*index) {
            next = fixed;
        } else {
            break;
        }
    }
    Ok(next)
}
fn read_type<'a>(
    ty: &'a Type,
    substitute: bool,
    environment: (&[(usize, &'a Type)], &'a ir::Tables),
    sessions: bool,
    work: &Work,
    map: &mut impl FnMut(usize) -> Result<usize, Reason>,
    builders: (&mut Vec<Copy<'a>>, &mut Forest),
) -> Result<(), Reason> {
    let (bindings, tables) = environment;
    let (jobs, done) = builders;
    if substitute {
        if let Type::Parameter(parameter) = ty {
            work.layout_pay(u64::try_from(bindings.len()).unwrap_or(u64::MAX))?;
            if let Some((_, arg)) =
                bindings.iter().find(|(known, _)| known == parameter)
            {
                work.layout_edges(1)?;
                work.transfer_vec::<Copy<'_>>(1)?;
                jobs.push(Copy::Read(arg, false));
                return Ok(());
            }
        }
    }
    if let Type::Session(slot) = ty {
        if !sessions {
            work.transfer_vec::<Type>(1)?;
            done.0.push(Type::Session(*slot));
            return Ok(());
        }
        let next = fixed_session(ty, tables, work)?;
        if matches!(next, Type::Session(_)) {
            work.transfer_vec::<Type>(1)?;
            done.0.push(Type::Session(*slot));
        } else {
            work.layout_edges(1)?;
            work.transfer_vec::<Copy<'_>>(1)?;
            jobs.push(Copy::Read(next, substitute));
        }
        return Ok(());
    }
    let arity = match ty {
        Type::Meaning { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Packed(arguments)
        | Type::All(arguments)
        | Type::Sum(arguments) => arguments.len(),
        Type::Array { .. } | Type::Function { .. } => 2,
        Type::Not(_) => 1,
        _ => 0,
    };
    work.layout_pay(u64::try_from(arity).unwrap_or(u64::MAX))?;
    work.layout_edges(arity.checked_add(1).ok_or(Reason::Budget)?)?;
    work.transfer_vec::<&Type>(arity)?;
    let (shape, parts): (_, Vec<&Type>) = match ty {
        Type::Unit => {
            work.transfer_vec::<Type>(1)?;
            done.0.push(Type::Unit);
            return Ok(());
        }
        Type::Parameter(p) => {
            work.transfer_vec::<Type>(1)?;
            done.0.push(Type::Parameter(*p));
            return Ok(());
        }
        Type::Number(n) => {
            work.layout_pay(
                u64::try_from(n.bit_length().div_ceil(64)).unwrap_or(u64::MAX),
            )?;
            work.transfer_vec::<Type>(1)?;
            work.transfer_alloc::<u64>(n.bit_length().div_ceil(64))?;
            done.0.push(Type::Number(n.clone()));
            return Ok(());
        }
        Type::Meaning { index, arguments } => {
            (Shape::Meaning(map(*index)?), arguments.iter().collect())
        }
        Type::Tuple(parts) => (Shape::Tuple, parts.iter().collect()),
        Type::Packed(parts) => (Shape::Packed, parts.iter().collect()),
        Type::All(parts) => (Shape::All, parts.iter().collect()),
        Type::Sum(parts) => (Shape::Sum, parts.iter().collect()),
        Type::Array { element, length } => {
            (Shape::Array, vec![element.as_ref(), length.as_ref()])
        }
        Type::Function { parameter, result } => {
            (Shape::Function, vec![parameter.as_ref(), result.as_ref()])
        }
        Type::Not(inner) => (Shape::Not, vec![inner.as_ref()]),
        Type::Session(_) => unreachable!(),
    };
    work.transfer_vec::<Copy<'_>>(
        parts.len().checked_add(1).ok_or_else(|| work.overflow())?,
    )?;
    jobs.push(Copy::Finish(shape, parts.len()));
    jobs.extend(
        parts
            .into_iter()
            .rev()
            .map(|part| Copy::Read(part, substitute)),
    );
    Ok(())
}
fn finish_type(
    shape: Shape,
    count: usize,
    done: &mut Forest,
    work: &Work,
) -> Result<(), Reason> {
    work.transfer_alloc::<Type>(count)?;
    work.transfer_vec::<Type>(1)?;
    let boxes = match shape {
        Shape::Array | Shape::Function => 2,
        Shape::Not => 1,
        Shape::Meaning(_)
        | Shape::Tuple
        | Shape::Packed
        | Shape::All
        | Shape::Sum => 0,
    };
    work.transfer_alloc::<Type>(boxes)?;
    let start = done.0.len() - count;
    // No fallible operation occurs after children leave their guard.
    let mut parts = done.0.split_off(start);
    let ty = match shape {
        Shape::Meaning(index) => Type::Meaning {
            index,
            arguments: parts,
        },
        Shape::Tuple => Type::Tuple(parts),
        Shape::Packed => Type::Packed(parts),
        Shape::All => Type::All(parts),
        Shape::Sum => Type::Sum(parts),
        Shape::Array => {
            let length = parts.pop().expect("length");
            let element = parts.pop().expect("element");
            Type::Array {
                element: Box::new(element),
                length: Box::new(length),
            }
        }
        Shape::Function => {
            let result = parts.pop().expect("result");
            let parameter = parts.pop().expect("parameter");
            Type::Function {
                parameter: Box::new(parameter),
                result: Box::new(result),
            }
        }
        Shape::Not => Type::Not(Box::new(parts.pop().expect("inner"))),
    };
    done.0.push(ty);
    Ok(())
}

use crate::value::{Prelude, Value};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Free {
    Parameter(usize),
    Session(usize),
}
#[derive(Default, Clone, PartialEq, Eq)]
struct Summary {
    resource: bool,
    exposed: BTreeSet<usize>,
    demanded: BTreeSet<usize>,
    unresolved: BTreeSet<Free>,
}
impl Summary {
    fn merge(&mut self, other: &Self, work: &Work) -> Result<(), Reason> {
        work.pay(1)?;
        self.resource |= other.resource;
        for p in &other.exposed {
            work.pay(1)?;
            self.exposed.insert(*p);
        }
        for p in &other.demanded {
            work.pay(1)?;
            self.demanded.insert(*p);
        }
        for p in &other.unresolved {
            work.pay(1)?;
            self.unresolved.insert(*p);
        }
        Ok(())
    }
    fn demand(
        &mut self,
        ty: &Type,
        formals: &[usize],
        work: &Work,
    ) -> Result<(), Reason> {
        let mut nodes = vec![ty];
        while let Some(node) = nodes.pop() {
            work.pay(1)?;
            match node {
                Type::Parameter(p) => {
                    work.pay(u64::try_from(formals.len()).unwrap_or(u64::MAX))?;
                    if formals.contains(p) {
                        self.demanded.insert(*p);
                    } else {
                        self.unresolved.insert(Free::Parameter(*p));
                    }
                }
                Type::Session(p) => {
                    self.unresolved.insert(Free::Session(*p));
                }
                _ => children(node, &mut nodes, work)?,
            }
        }
        Ok(())
    }
}
struct Template {
    parameters: Vec<usize>,
    resource: bool,
    constructors: Vec<Vec<Forest>>,
    stamp: Option<Rc<()>>,
    summary: Summary,
}
pub(super) struct Frozen {
    root: Forest,
    templates: BTreeMap<usize, Template>,
    prelude: Rc<Prelude>,
    label: String,
    direct: Option<ResourceType>,
    ordinary: bool,
    exposes_resources: bool,
    association: Vec<(usize, Rc<()>)>,
    issued: crate::value::resource::Issued,
}
impl core::fmt::Debug for Frozen {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("FrozenExpectation")
    }
}
pub(super) fn children<'a>(
    ty: &'a Type,
    nodes: &mut Vec<&'a Type>,
    work: &Work,
) -> Result<(), Reason> {
    children_with(ty, nodes, work, |ty| ty)
}
pub(super) fn children_with<'a, T>(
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
fn capture_templates(
    root: &Type,
    tables: &ir::Tables,
    work: &Work,
) -> Result<BTreeMap<usize, Template>, Reason> {
    let mut pending = Vec::new();
    nominals(root, &mut pending, work)?;
    let mut templates = BTreeMap::new();
    while let Some(index) = pending.pop() {
        work.pay(1)?;
        if templates.contains_key(&index) {
            continue;
        }
        let Some(meaning) = tables.meanings.get(index) else {
            return Err(Reason::Host("invalid resource type".into()));
        };
        work.pay(u64::try_from(meaning.parameters.len()).unwrap_or(u64::MAX))?;
        let mut template = Template {
            parameters: meaning.parameters.clone(),
            resource: meaning.resource,
            constructors: Vec::new(),
            stamp: None,
            summary: Summary::default(),
        };
        // Resource payload fields do not describe script-visible values.
        if !meaning.resource {
            for constructor in &meaning.constructors {
                work.pay(1)?;
                let mut fields = Vec::new();
                for field in &constructor.fields {
                    work.pay(1)?;
                    let copied = materialize(
                        &field.ty,
                        &[],
                        &[],
                        tables,
                        work,
                        &mut Ok,
                    )?;
                    nominals(&copied.0[0], &mut pending, work)?;
                    fields.push(copied);
                }
                template.constructors.push(fields);
            }
        }
        templates.insert(index, template);
    }
    Ok(templates)
}

impl Frozen {
    pub(super) fn capture(
        ty: &Type,
        tables: &ir::Tables,
        prelude: Rc<Prelude>,
        work: &Work,
    ) -> Result<Self, Reason> {
        let ordinary = work.independent();
        let work = if work.charges_resources(tables) {
            work
        } else {
            &ordinary
        };
        if !work.charges_resources(tables) {
            return Ok(Self {
                root: materialize(ty, &[], &[], tables, work, &mut Ok)?,
                templates: BTreeMap::new(),
                prelude,
                label: super::fits::named_with(ty, tables, work)?,
                direct: None,
                ordinary: true,
                exposes_resources: false,
                association: Vec::new(),
                issued: crate::value::resource::Issued::default(),
            });
        }
        let root = materialize(ty, &[], &[], tables, work, &mut Ok)?;
        let templates = capture_templates(&root.0[0], tables, work)?;
        let label = match &root.0[0] {
            Type::Meaning { index, .. } => tables
                .meanings
                .get(*index)
                .map_or("checked value", |m| m.label.as_str()),
            _ => "checked value",
        };
        work.pay(u64::try_from(label.len()).unwrap_or(u64::MAX))?;
        let mut frozen = Self {
            root,
            templates,
            prelude,
            label: label.into(),
            direct: None,
            ordinary: false,
            exposes_resources: false,
            association: Vec::new(),
            issued: crate::value::resource::Issued::default(),
        };
        loop {
            let mut changed = false;
            work.pay(
                u64::try_from(frozen.templates.len()).unwrap_or(u64::MAX),
            )?;
            let keys: Vec<_> = frozen.templates.keys().copied().collect();
            for index in keys {
                work.pay(1)?;
                let template = &frozen.templates[&index];
                let mut summary = Summary::default();
                for constructor in &template.constructors {
                    for field in constructor {
                        summary.merge(
                            &frozen.summary(
                                &field.0[0],
                                &template.parameters,
                                work,
                            )?,
                            work,
                        )?;
                    }
                }
                work.pay(
                    u64::try_from(
                        summary.exposed.len()
                            + summary.demanded.len()
                            + summary.unresolved.len()
                            + template.summary.exposed.len()
                            + template.summary.demanded.len()
                            + template.summary.unresolved.len(),
                    )
                    .unwrap_or(u64::MAX),
                )?;
                if summary != template.summary {
                    frozen
                        .templates
                        .get_mut(&index)
                        .expect("template")
                        .summary = summary;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        frozen.finish_capture(tables, work)?;
        Ok(frozen)
    }
    fn finish_capture(
        &mut self,
        tables: &ir::Tables,
        work: &Work,
    ) -> Result<(), Reason> {
        let summary = self.summary(&self.root.0[0], &[], work)?;
        if !summary.unresolved.is_empty() {
            return Err(Reason::Host("nonconcrete resource identity".into()));
        }
        self.exposes_resources = summary.resource;
        let required = self.required_stamps(work)?;
        for index in required {
            work.pay(1)?;
            self.templates.get_mut(&index).expect("template").stamp =
                Some(tables.resource_cache.stamp(index));
        }
        if let Type::Meaning { index, .. } = &self.root.0[0] {
            if self.templates[index].resource {
                self.direct = Some(self.witness(&self.root.0[0], work)?);
            }
        }
        let association = {
            work.pay(1)?;
            let mut roots = vec![&self.root.0[0]];
            for template in self.templates.values() {
                work.pay(1)?;
                for constructor in &template.constructors {
                    work.pay(1)?;
                    for field in constructor {
                        work.pay(1)?;
                        roots.push(&field.0[0]);
                    }
                }
            }
            capture_bindings(&roots, tables, work)?
        };
        self.association = association;
        // A shared snapshot: later stamps copy the cache, not this capture.
        self.issued = tables.resource_cache.issued();
        Ok(())
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn summary(
        &self,
        ty: &Type,
        formals: &[usize],
        work: &Work,
    ) -> Result<Summary, Reason> {
        enum Job<'a> {
            Read(&'a Type),
            Join(&'a Type, usize),
        }
        let mut jobs = vec![Job::Read(ty)];
        let mut done: Vec<Summary> = Vec::new();
        while let Some(job) = jobs.pop() {
            work.pay(1)?;
            match job {
                Job::Read(node) => {
                    let mut immediate = Summary::default();
                    let descend = match node {
                        Type::Parameter(p) => {
                            work.pay(
                                u64::try_from(formals.len())
                                    .unwrap_or(u64::MAX),
                            )?;
                            if formals.contains(p) {
                                immediate.exposed.insert(*p);
                            }
                            false
                        }
                        Type::Meaning { index, arguments } => {
                            let template = &self.templates[index];
                            if template.resource {
                                immediate.resource = true;
                                for argument in arguments {
                                    immediate
                                        .demand(argument, formals, work)?;
                                }
                                false
                            } else if Some(*index) == self.prelude.vec
                                || Some(*index) == self.prelude.deque
                            {
                                true
                            } else {
                                !template.constructors.is_empty()
                            }
                        }
                        Type::Tuple(_) | Type::Packed(_) => true,
                        Type::Array { length, .. } => {
                            !matches!(length.as_ref(),Type::Number(n) if n.to_u64()==Some(0))
                        }
                        _ => false,
                    };
                    if !descend {
                        done.push(immediate);
                        continue;
                    }
                    let mut parts = Vec::new();
                    match node {
                        Type::Array { element, .. } => {
                            work.pay(1)?;
                            parts.push(element.as_ref());
                        }
                        _ => children(node, &mut parts, work)?,
                    }
                    jobs.push(Job::Join(node, parts.len()));
                    jobs.extend(parts.into_iter().rev().map(Job::Read));
                }
                Job::Join(node, count) => {
                    let values = done.split_off(done.len() - count);
                    let result =
                        self.joined_summary(node, &values, formals, work)?;
                    done.push(result);
                }
            }
        }
        Ok(done.pop().expect("summary"))
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn joined_summary(
        &self,
        node: &Type,
        values: &[Summary],
        formals: &[usize],
        work: &Work,
    ) -> Result<Summary, Reason> {
        let mut result = Summary::default();
        if let Type::Meaning { index, arguments } = node {
            if Some(*index) == self.prelude.vec
                || Some(*index) == self.prelude.deque
            {
                if let Some(element) = values.first() {
                    result.merge(element, work)?;
                }
            } else {
                let template = &self.templates[index];
                result.resource = template.summary.resource;
                for free in &template.summary.unresolved {
                    work.pay(1)?;
                    result.unresolved.insert(*free);
                }
                for (position, parameter) in
                    template.parameters.iter().enumerate()
                {
                    work.pay(1)?;
                    if template.summary.exposed.contains(parameter) {
                        if let Some(value) = values.get(position) {
                            result.merge(value, work)?;
                        }
                    }
                    if template.summary.demanded.contains(parameter) {
                        if let Some(argument) = arguments.get(position) {
                            result.demand(argument, formals, work)?;
                        }
                    }
                }
            }
        } else {
            for value in values {
                result.merge(value, work)?;
            }
        }
        Ok(result)
    }

    pub(super) fn direct(
        &self,
    ) -> Result<ResourceType, crate::value::resource::ResourceError> {
        self.direct
            .clone()
            .ok_or(crate::value::resource::ResourceError::NotResourceResult)
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn required_stamps(&self, work: &Work) -> Result<BTreeSet<usize>, Reason> {
        let mut required = BTreeSet::new();
        let mut expanded = BTreeSet::new();
        let mut nodes = vec![(&self.root.0[0], false)];
        while let Some((node, identity)) = nodes.pop() {
            work.pay(1)?;
            if let Type::Meaning { index, arguments } = node {
                let template = &self.templates[index];
                if identity || template.resource {
                    work.pay(
                        u64::try_from(required.len())
                            .unwrap_or(u64::MAX)
                            .saturating_add(1),
                    )?;
                    required.insert(*index);
                    work.pay(
                        u64::try_from(arguments.len()).unwrap_or(u64::MAX),
                    )?;
                    nodes.extend(arguments.iter().map(|arg| (arg, true)));
                } else if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque
                {
                    if let Some(element) = arguments.first() {
                        nodes.push((element, false));
                    }
                } else if !template.constructors.is_empty() {
                    for (position, parameter) in
                        template.parameters.iter().enumerate()
                    {
                        work.pay(1)?;
                        if let Some(argument) = arguments.get(position) {
                            if template.summary.demanded.contains(parameter) {
                                nodes.push((argument, true));
                            }
                            if template.summary.exposed.contains(parameter) {
                                nodes.push((argument, false));
                            }
                        }
                    }
                    work.pay(
                        u64::try_from(expanded.len())
                            .unwrap_or(u64::MAX)
                            .saturating_add(1),
                    )?;
                    if expanded.insert(*index) {
                        for constructor in &template.constructors {
                            for field in constructor {
                                work.pay(1)?;
                                nodes.push((&field.0[0], false));
                            }
                        }
                    }
                }
            } else if identity {
                let mut parts = Vec::new();
                children(node, &mut parts, work)?;
                nodes.extend(parts.into_iter().map(|part| (part, true)));
            } else {
                match node {
                    Type::Tuple(parts) | Type::Packed(parts) => {
                        work.pay(
                            u64::try_from(parts.len()).unwrap_or(u64::MAX),
                        )?;
                        nodes.extend(parts.iter().map(|part| (part, false)));
                    }
                    Type::Array { element, length } if !matches!(length.as_ref(),Type::Number(n) if n.to_u64()==Some(0)) =>
                    {
                        nodes.push((element, false));
                    }
                    _ => {}
                }
            }
        }
        Ok(required)
    }
    fn witness(&self, ty: &Type, work: &Work) -> Result<ResourceType, Reason> {
        // Template indices remain frozen; only stamp identity crosses contexts.
        let mut stamps = Vec::new();
        let root = materialize(
            ty,
            &[],
            &[],
            &ir::Tables::default(),
            work,
            &mut |index| {
                let stamp = self
                    .templates
                    .get(&index)
                    .and_then(|template| template.stamp.as_ref())
                    .ok_or_else(|| {
                        Reason::Host("nonconcrete resource identity".into())
                    })?;
                for (local, known) in stamps.iter().enumerate() {
                    work.pay(1)?;
                    if Rc::ptr_eq(known, stamp) {
                        return Ok(local);
                    }
                }
                work.pay(1)?;
                stamps.push(Rc::clone(stamp));
                Ok(stamps.len() - 1)
            },
        )?;
        Ok(ResourceType(Rc::new(Descriptor { root, stamps })))
    }
}
const fn projection_error(reason: &Reason) -> ResourceError {
    if matches!(reason, Reason::Budget) {
        ResourceError::Budget
    } else {
        ResourceError::NonConcrete
    }
}

impl Frozen {
    pub(super) fn project(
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
        let empty = ir::Tables::default();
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

fn nominals(
    ty: &Type,
    pending: &mut Vec<usize>,
    work: &Work,
) -> Result<(), Reason> {
    let mut nodes = vec![ty];
    while let Some(node) = nodes.pop() {
        work.pay(1)?;
        if let Type::Meaning { index, .. } = node {
            pending.push(*index);
        }
        children(node, &mut nodes, work)?;
    }
    Ok(())
}

/// Hidden references are forbidden in data-only admission. Shared immutable DAG
/// allocations are visited once, including captures and partial applications.
pub(super) fn data_only(value: &Value, work: &Work) -> Result<bool, Reason> {
    scan_data_only(value, work, false)
}
pub(super) fn logical_data_only(
    value: &Value,
    work: &Work,
) -> Result<bool, Reason> {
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

pub(super) fn data_charge(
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

pub(super) fn allocation(value: &Value) -> Option<(u8, usize)> {
    Some(match value {
        Value::Seq(x) => (0, Rc::as_ptr(x) as usize),
        Value::Tuple(x) => (1, Rc::as_ptr(x) as usize),
        Value::Record(x) => (2, Rc::as_ptr(x) as usize),
        Value::Packed(x) => (3, Rc::as_ptr(x) as usize),
        Value::Function(x) => (4, Rc::as_ptr(x) as usize),
        _ => return None,
    })
}
fn equal(
    a: &Type,
    b: &Type,
    work: &Work,
    nominal: &mut impl FnMut(usize, usize) -> bool,
) -> Result<bool, Reason> {
    work.edges(1)?;
    let mut nodes = vec![(a, b)];
    while let Some((a, b)) = nodes.pop() {
        work.nodes(1)?;
        work.pay(1)?;
        match (a, b) {
            (
                Type::Meaning {
                    index: i,
                    arguments: a,
                },
                Type::Meaning {
                    index: j,
                    arguments: b,
                },
            ) => {
                if !nominal(*i, *j) || a.len() != b.len() {
                    return Ok(false);
                }
                work.pay(u64::try_from(a.len()).unwrap_or(u64::MAX))?;
                work.edges(a.len())?;
                nodes.extend(a.iter().zip(b));
            }
            (Type::Tuple(a), Type::Tuple(b))
            | (Type::Packed(a), Type::Packed(b))
            | (Type::All(a), Type::All(b))
            | (Type::Sum(a), Type::Sum(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                work.pay(u64::try_from(a.len()).unwrap_or(u64::MAX))?;
                work.edges(a.len())?;
                nodes.extend(a.iter().zip(b));
            }
            (
                Type::Array {
                    element: a,
                    length: n,
                },
                Type::Array {
                    element: b,
                    length: m,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: n,
                },
                Type::Function {
                    parameter: b,
                    result: m,
                },
            ) => {
                work.edges(2)?;
                nodes.push((a, b));
                nodes.push((n, m));
            }
            (Type::Not(a), Type::Not(b)) => {
                work.edges(1)?;
                nodes.push((a, b));
            }
            (Type::Unit, Type::Unit) => {}
            (Type::Parameter(a), Type::Parameter(b))
            | (Type::Session(a), Type::Session(b))
                if a == b => {}
            (Type::Number(a), Type::Number(b)) => {
                work.pay(
                    u64::try_from(
                        a.bit_length().max(b.bit_length()).div_ceil(64),
                    )
                    .unwrap_or(u64::MAX),
                )?;
                if a != b {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}
impl Frozen {
    pub(super) fn mismatch(&self) -> Reason {
        self.misfit("reply")
    }
    pub(super) fn input_mismatch(&self) -> Reason {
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
        (empty, tables): (&ir::Tables, &ir::Tables),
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
            if !matches!(value, Value::F32(_)) {
                return Ok(false);
            }
        } else if Some(*index) == self.prelude.f64 {
            if !matches!(value, Value::F64(_)) {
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
            } else if !data_only(value, work)? {
                return Ok(false);
            }
        } else if template.constructors.is_empty() {
            if !data_only(value, work)? {
                let Value::Packed(packed) = value else {
                    return Ok(false);
                };
                return self.associated(ty, packed, work);
            }
            if !super::fits::host_built(value, ty, tables, work)? {
                return Ok(false);
            }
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

    pub(super) fn fits(
        &self,
        value: &Value,
        tables: &ir::Tables,
        work: &Work,
    ) -> Result<bool, Reason> {
        if self.ordinary {
            return super::fits::fits(
                value,
                &self.root.0[0],
                tables,
                &self.prelude,
                work,
            );
        }
        let empty = ir::Tables::default();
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
            if let Some(identity) = allocation(value) {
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
                    if !data_only(value, work)? {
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
                equal_bindings(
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
        if !data_only(value, work)? && !self.issued_value(value, work)? {
            return Ok(None);
        }
        Ok(Some(part))
    }
}

pub(super) fn equal_current(
    a: &Type,
    b: &Type,
    work: &Work,
) -> Result<bool, Reason> {
    equal(a, b, work, &mut |a, b| a == b)
}

pub(super) fn concrete(ty: &Type, work: &Work) -> Result<bool, Reason> {
    let mut nodes = vec![ty];
    while let Some(node) = nodes.pop() {
        work.pay(1)?;
        if matches!(node, Type::Parameter(_) | Type::Session(_)) {
            return Ok(false);
        }
        children(node, &mut nodes, work)?;
    }
    Ok(true)
}

pub(super) use crate::compile::dispatch::Selected as Selection;

pub(super) fn matches<'a>(
    pattern: &Type,
    actual: &'a Type,
    bindings: &mut Vec<(usize, &'a Type)>,
    work: &Work,
) -> Result<bool, Reason> {
    work.edges(1)?;
    let mut nodes = vec![(pattern, actual)];
    while let Some((pattern, actual)) = nodes.pop() {
        work.nodes(1)?;
        work.pay(1)?;
        match (pattern, actual) {
            (Type::Parameter(parameter), actual) => {
                let mut bound = None;
                for (known, value) in bindings.iter() {
                    work.pay(1)?;
                    if known == parameter {
                        bound = Some(*value);
                        break;
                    }
                }
                if let Some(bound) = bound {
                    if !equal(bound, actual, work, &mut |a, b| a == b)? {
                        return Ok(false);
                    }
                } else {
                    work.pay(1)?;
                    work.nodes(1)?;
                    work.edges(1)?;
                    bindings.push((*parameter, actual));
                }
            }
            (
                Type::Meaning {
                    index: a,
                    arguments: x,
                },
                Type::Meaning {
                    index: b,
                    arguments: y,
                },
            ) => {
                if a != b || x.len() != y.len() {
                    return Ok(false);
                }
                work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                work.edges(x.len())?;
                nodes.extend(x.iter().zip(y));
            }
            (Type::Tuple(x), Type::Tuple(y))
            | (Type::Packed(x), Type::Packed(y))
            | (Type::All(x), Type::All(y))
            | (Type::Sum(x), Type::Sum(y)) => {
                if x.len() != y.len() {
                    return Ok(false);
                }
                work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                work.edges(x.len())?;
                nodes.extend(x.iter().zip(y));
            }
            (
                Type::Array {
                    element: a,
                    length: n,
                },
                Type::Array {
                    element: b,
                    length: m,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: n,
                },
                Type::Function {
                    parameter: b,
                    result: m,
                },
            ) => {
                work.edges(2)?;
                nodes.push((a, b));
                nodes.push((n, m));
            }
            (Type::Not(a), Type::Not(b)) => {
                work.edges(1)?;
                nodes.push((a, b));
            }
            (Type::Unit, Type::Unit) => {}
            (Type::Number(a), Type::Number(b)) => {
                work.pay(
                    u64::try_from(
                        a.bit_length().max(b.bit_length()).div_ceil(64),
                    )
                    .unwrap_or(u64::MAX),
                )?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Session(a), Type::Session(b)) if a == b => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}
pub(super) fn select(
    tables: &ir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
    work: &Work,
) -> Result<Option<Selection>, Reason> {
    if let Some(meter) = &work.admission {
        meter.members(1).map_err(|_| Reason::Budget)?;
    }
    let mut found: Option<Selection> = None;
    let rows = tables
        .dispatch
        .get(member)
        .ok_or_else(|| Reason::Host("invalid dispatch reference".into()))?;
    for (index, row) in rows.rows.iter().enumerate() {
        work.nodes(1)?;
        work.pay(1)?;
        let mut bindings = Vec::new();
        if !matches(&row.receiver, receiver, &mut bindings, work)? {
            continue;
        }
        if let (Some(pattern), Some(actual)) = (&row.argument, argument) {
            if !matches(pattern, actual, &mut bindings, work)? {
                continue;
            }
        }
        let mut selected = Selection {
            row: index,
            bindings: Vec::new(),
        };
        for (parameter, ty) in bindings {
            let mut copied = materialize(ty, &[], &[], tables, work, &mut Ok)?;
            work.edges(1)?;
            selected
                .bindings
                .push((parameter, copied.0.pop().expect("binding")));
        }
        if matches!(row.target, ir::Implementation::Field(_)) {
            return Ok(Some(selected));
        }
        if found.as_ref().is_none_or(|earlier| {
            row.target
                .replaces_derived(&rows.rows[earlier.row].target, tables)
        }) {
            found = Some(selected);
        }
    }
    Ok(found)
}
pub(super) fn current(
    ty: &ResourceType,
    tables: &ir::Tables,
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
        tables: &ir::Tables,
        left: Option<u64>,
    ) -> (Result<Type, Reason>, u64) {
        let work = Work::new(left);
        let ty = current(self, tables, &work)
            .map(|mut copied| copied.0.pop().expect("current type"));
        (ty, work.spent())
    }
}

pub(super) fn materialize_borrowed(
    ty: &Type,
    bindings: &[(usize, &Type)],
    tables: &ir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    materialize_bound(ty, bindings, tables, work, true, &mut Ok)
}

pub(super) fn substitute_bindings(
    ty: &Type,
    bindings: &[(usize, Type)],
    tables: &ir::Tables,
    work: &Work,
) -> Result<Type, Reason> {
    let ordinary = work.independent();
    let work = if work.charges_resources(tables) {
        work
    } else {
        &ordinary
    };
    work.layout_pay(u64::try_from(bindings.len()).unwrap_or(u64::MAX))?;
    work.layout_edges(bindings.len())?;
    work.transfer_vec::<(usize, &Type)>(bindings.len())?;
    let borrowed: Vec<_> = bindings
        .iter()
        .map(|(parameter, ty)| (*parameter, ty))
        .collect();
    let mut copied =
        materialize_bound(ty, &borrowed, tables, work, true, &mut Ok)?;
    Ok(copied.0.pop().expect("substitution"))
}

pub(super) fn copy_guarded_closure(
    closure: &crate::value::Closure,
    program: &crate::mir::Program,
    tables: &ir::Tables,
    work: &Work,
) -> Result<crate::value::Closure, Reason> {
    copy_closure_mode(closure, program, tables, work, true)
}
fn copy_closure_mode(
    closure: &crate::value::Closure,
    program: &crate::mir::Program,
    tables: &ir::Tables,
    work: &Work,
    guarded: bool,
) -> Result<crate::value::Closure, Reason> {
    let ordinary = work.independent();
    if guarded {
        work.pay(1)?;
        work.pay(u64::try_from(closure.captures.len()).unwrap_or(u64::MAX))?;
        work.pay(u64::try_from(closure.filled.len()).unwrap_or(u64::MAX))?;
    }
    let callable = program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.protocol_result.as_ref())
        .map(|result| result.meaning);
    let mut meanings = Forest::default();
    for (position, ty) in closure.meanings.iter().enumerate() {
        let charged = position < program.bodies[closure.body].hidden.len()
            && (guarded
                || work.charges_resources(tables)
                || callable == Some(position));
        let mut copied = materialize(
            ty,
            &[],
            &[],
            tables,
            if charged { work } else { &ordinary },
            &mut Ok,
        )?;
        meanings.0.push(copied.0.pop().expect("closure witness"));
    }
    // Keep all type roots guarded until the last fallible guard copy succeeds.
    let guards = copy_guards(&closure.guards, tables, work)?;
    Ok(crate::value::Closure {
        body: closure.body,
        captures: closure.captures.clone(),
        meanings: core::mem::take(&mut meanings.0),
        filled: closure.filled.clone(),
        guards,
    })
}

/// Capture raw-context syntax bindings without expanding layouts or demanding free slots.
pub(super) fn capture_bindings(
    roots: &[&Type],
    tables: &ir::Tables,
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
fn equal_bindings(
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
pub(super) fn packed_type(
    packed: &crate::value::Packed,
    target: bool,
    tables: &ir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    let ty = if target {
        packed.target_type()
    } else {
        packed.source_type()
    };
    let proof = if data_only(packed.value(), work)? {
        None
    } else {
        packed.association()
    };
    materialize(ty, &[], &[], &ir::Tables::default(), work, &mut |index| {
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
                    Reason::Host("missing packed identity".into())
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
pub(super) fn packed_link(
    outer: &crate::value::Packed,
    inner: &crate::value::Packed,
    work: &Work,
) -> Result<bool, Reason> {
    if data_only(outer.value(), work)? {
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
pub(super) fn pack(
    mut roots: Forest,
    value: Value,
    tables: &ir::Tables,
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
    /// The reason is a `Host` one for a resource of a retired or different
    /// context, or for layers that do not agree; `Budget` when `left` runs
    /// out.
    ///
    /// # Panics
    /// Never: the pack holds the two roots it was given.
    pub fn pack_current(
        source: Type,
        target: Type,
        value: Value,
        tables: &ir::Tables,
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
        tables: &ir::Tables,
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

pub(super) fn validate_current(
    value: &Value,
    tables: &ir::Tables,
    work: &Work,
) -> Result<(), Reason> {
    if data_only(value, work)? {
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
                    drop(packed_type(packed, false, tables, work)?);
                    drop(packed_type(packed, true, tables, work)?);
                }
                if let Value::Packed(inner) = packed.value() {
                    if !packed_link(packed, inner, work)? {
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
impl Frozen {
    fn issued_stamp(
        &self,
        stamp: &Rc<()>,
        work: &Work,
    ) -> Result<bool, Reason> {
        work.pay(1)?;
        Ok(self.issued.contains(stamp))
    }
    fn associated(
        &self,
        expected: &Type,
        packed: &crate::value::Packed,
        work: &Work,
    ) -> Result<bool, Reason> {
        let Some(proof) = packed.association() else {
            return Ok(false);
        };
        if !equal_bindings(
            expected,
            &self.association,
            packed.target_type(),
            &proof.bindings,
            work,
        )? {
            return Ok(false);
        }
        if let Value::Packed(inner) = packed.value() {
            if !packed_link(packed, inner, work)? {
                return Ok(false);
            }
        }
        self.issued_value(packed.value(), work).and_then(|valid| {
            if !valid {
                return Ok(false);
            }
            for (_, stamp) in &proof.bindings {
                if !self.issued_stamp(stamp, work)? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }
    fn issued_value(&self, value: &Value, work: &Work) -> Result<bool, Reason> {
        let mut pending = vec![value];
        let mut seen = BTreeSet::new();
        while let Some(value) = pending.pop() {
            work.pay(1)?;
            if allocation(value).is_some_and(|key| !seen.insert(key)) {
                continue;
            }
            match value {
                Value::Resource(reference) => {
                    for stamp in &reference.resource_type().0.stamps {
                        if !self.issued_stamp(stamp, work)? {
                            return Ok(false);
                        }
                    }
                }
                Value::Packed(packed) => {
                    let Some(proof) = packed.association() else {
                        if !data_only(value, work)? {
                            return Ok(false);
                        }
                        continue;
                    };
                    for (_, stamp) in &proof.bindings {
                        if !self.issued_stamp(stamp, work)? {
                            return Ok(false);
                        }
                    }
                    if let Value::Packed(inner) = packed.value() {
                        if !packed_link(packed, inner, work)? {
                            return Ok(false);
                        }
                    }
                    pending.push(packed.value());
                }
                Value::Seq(x) | Value::Tuple(x) => {
                    work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                    pending.extend(x.iter());
                }
                Value::Record(x) => {
                    work.pay(
                        u64::try_from(x.fields.len()).unwrap_or(u64::MAX),
                    )?;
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
        Ok(true)
    }
}

pub(super) fn source_link(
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

#[cfg(test)]
pub(super) mod tests;

#[derive(Clone, Copy)]
enum PredicateShape {
    All,
    Any,
    Function,
    Not,
}
enum PredicateCopy<'a> {
    Read(&'a ir::Predicate),
    Finish(PredicateShape, usize),
}

/// Exact predicate syntax copy. This never substitutes a creator parameter or Session.
#[allow(
    clippy::too_many_lines,
    reason = "one worklist copy with an arm per predicate variant"
)]
pub(super) fn copy_predicate(
    predicate: &ir::Predicate,
    tables: &ir::Tables,
    work: &Work,
) -> Result<crate::value::resource::Predicates, Reason> {
    use crate::value::resource::Predicates;
    work.pay(1)?;
    work.edges(1)?;
    let mut jobs = vec![PredicateCopy::Read(predicate)];
    let mut first = true;
    let mut done = Predicates::default();
    while let Some(job) = jobs.pop() {
        if !first {
            work.pay(1)?;
        }
        first = false;
        match job {
            PredicateCopy::Read(predicate) => {
                work.nodes(1)?;
                match predicate {
                    ir::Predicate::All(parts) | ir::Predicate::Any(parts) => {
                        work.pay(
                            u64::try_from(parts.len()).unwrap_or(u64::MAX),
                        )?;
                        let shape =
                            if matches!(predicate, ir::Predicate::All(_)) {
                                PredicateShape::All
                            } else {
                                PredicateShape::Any
                            };
                        work.edges(
                            parts.len().checked_add(1).ok_or(Reason::Budget)?,
                        )?;
                        jobs.push(PredicateCopy::Finish(shape, parts.len()));
                        jobs.extend(
                            parts.iter().rev().map(PredicateCopy::Read),
                        );
                    }
                    ir::Predicate::Function { parameter, result } => {
                        work.edges(3)?;
                        work.pay(2)?;
                        jobs.push(PredicateCopy::Finish(
                            PredicateShape::Function,
                            2,
                        ));
                        jobs.push(PredicateCopy::Read(result));
                        jobs.push(PredicateCopy::Read(parameter));
                    }
                    ir::Predicate::Not(inner) => {
                        work.pay(1)?;
                        work.edges(2)?;
                        jobs.push(PredicateCopy::Finish(
                            PredicateShape::Not,
                            1,
                        ));
                        jobs.push(PredicateCopy::Read(inner));
                    }
                    ir::Predicate::Nonzero { when_integer } => {
                        work.pay(1)?;
                        done.0.push(ir::Predicate::Nonzero {
                            when_integer: *when_integer,
                        });
                    }
                    ir::Predicate::Test { index, meanings } => {
                        work.pay(
                            u64::try_from(meanings.len()).unwrap_or(u64::MAX),
                        )?;
                        let mut copied = Forest::default();
                        for ty in meanings {
                            let mut one = materialize_bound(
                                ty,
                                &[],
                                tables,
                                work,
                                false,
                                &mut Ok,
                            )?;
                            copied
                                .0
                                .push(one.0.pop().expect("raw predicate type"));
                        }
                        work.pay(1)?;
                        done.0.push(ir::Predicate::Test {
                            index: *index,
                            meanings: core::mem::take(&mut copied.0),
                        });
                    }
                }
            }
            PredicateCopy::Finish(shape, count) => {
                let mut parts = done.0.split_off(done.0.len() - count);
                let copied = match shape {
                    PredicateShape::All => ir::Predicate::All(parts),
                    PredicateShape::Any => ir::Predicate::Any(parts),
                    PredicateShape::Function => {
                        let result = parts.pop().expect("predicate result");
                        let parameter =
                            parts.pop().expect("predicate parameter");
                        ir::Predicate::Function {
                            parameter: Box::new(parameter),
                            result: Box::new(result),
                        }
                    }
                    PredicateShape::Not => ir::Predicate::Not(Box::new(
                        parts.pop().expect("predicate part"),
                    )),
                };
                done.0.push(copied);
            }
        }
    }
    Ok(done)
}

pub(super) fn copy_guard(
    guard: &crate::value::Guard,
    tables: &ir::Tables,
    work: &Work,
) -> Result<crate::value::Guard, Reason> {
    work.pay(2)?; // guard record and its shared witness association
    let mut predicate = copy_predicate(&guard.predicate, tables, work)?;
    Ok(crate::value::Guard {
        spot: guard.spot,
        entry: guard.entry,
        predicate: predicate.0.pop().expect("guard predicate"),
        witnesses: guard.witnesses.clone(),
    })
}

pub(super) fn copy_guards(
    guards: &[crate::value::Guard],
    tables: &ir::Tables,
    work: &Work,
) -> Result<Vec<crate::value::Guard>, Reason> {
    work.pay(u64::try_from(guards.len()).unwrap_or(u64::MAX))?;
    let mut copied = Vec::with_capacity(guards.len());
    for guard in guards {
        copied.push(copy_guard(guard, tables, work)?);
    }
    Ok(copied)
}
