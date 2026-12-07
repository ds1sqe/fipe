use crate::{
    hir::{self, owned::Forest, Type},
    meter::{RunBound, RunMeter},
    value::Reason,
};
use alloc::{boxed::Box, rc::Rc, vec, vec::Vec};
use core::cell::Cell;

pub struct Work {
    left: Cell<Option<u64>>,
    spent: Cell<u64>,
    pub admission: Option<Rc<crate::meter::RunMeter>>,
    ordinary_resources: bool,
}
impl Work {
    #[must_use]
    pub const fn new(left: Option<u64>) -> Self {
        Self {
            left: Cell::new(left),
            spent: Cell::new(0),
            admission: None,
            ordinary_resources: false,
        }
    }
    pub const fn bounded(meter: Rc<crate::meter::RunMeter>) -> Self {
        Self::bounded_with_left(meter, None)
    }
    pub const fn bounded_with_left(
        meter: Rc<crate::meter::RunMeter>,
        left: Option<u64>,
    ) -> Self {
        Self {
            left: Cell::new(left),
            spent: Cell::new(0),
            admission: Some(meter),
            ordinary_resources: false,
        }
    }
    #[must_use]
    pub const fn with_pricing(mut self, ordinary: bool) -> Self {
        self.ordinary_resources = ordinary;
        self
    }
    pub const fn charges_resources(&self, tables: &hir::Tables) -> bool {
        tables.has_resources && !self.ordinary_resources
    }
    pub fn render(
        &self,
        value: &crate::value::Value,
        tables: &hir::Tables,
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
    pub const fn is_bounded(&self) -> bool {
        self.admission.is_some()
    }
    /// Proof quotas are shared, while original VM fuel remains independent.
    #[must_use]
    pub fn independent(&self) -> Self {
        self.admission
            .as_ref()
            .map_or_else(
                || Self::new(None),
                |meter| Self::bounded(Rc::clone(meter)),
            )
            .with_pricing(self.ordinary_resources)
    }
    pub fn proof(&self, units: u64) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.work(units).map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub fn overflow(&self) -> Reason {
        if let Some(meter) = &self.admission {
            meter.refuse(crate::meter::RunBound::Work);
        }
        Reason::Budget
    }
    pub fn sum(&self, left: usize, right: usize) -> Result<usize, Reason> {
        left.checked_add(right).ok_or_else(|| self.overflow())
    }
    pub fn product(&self, left: usize, right: usize) -> Result<usize, Reason> {
        left.checked_mul(right).ok_or_else(|| self.overflow())
    }
    /// Allocation slots and copies contribute work as in nodes/edges.
    pub fn allocation(
        &self,
        nodes: usize,
        edges: usize,
        work: usize,
    ) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            let work = u64::try_from(self.sum(self.sum(nodes, edges)?, work)?)
                .map_err(|_| self.overflow())?;
            meter
                .reserve(crate::meter::Charges {
                    nodes,
                    edges,
                    work,
                    members: 0,
                })
                .map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub fn nodes(&self, nodes: usize) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.nodes(nodes).map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub fn edges(&self, edges: usize) -> Result<(), Reason> {
        if let Some(meter) = &self.admission {
            meter.edges(edges).map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub fn pay(&self, units: u64) -> Result<(), Reason> {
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
    pub fn transfer_alloc<T>(&self, count: usize) -> Result<(), Reason> {
        if let Some(meter) =
            self.admission.as_ref().filter(|meter| meter.is_transfer())
        {
            meter
                .transfer_allocation::<T>(count)
                .map_err(|_| Reason::Budget)?;
        }
        Ok(())
    }
    pub fn transfer_vec<T>(&self, count: usize) -> Result<(), Reason> {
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
    pub fn layout_nodes(&self, count: usize) -> Result<(), Reason> {
        self.admission
            .as_ref()
            .filter(|meter| meter.is_transfer())
            .map_or_else(
                || self.nodes(count),
                |meter| {
                    meter
                        .transfer_charge(crate::meter::Charges {
                            nodes: count,
                            work: u64::try_from(count).unwrap_or(u64::MAX),
                            ..crate::meter::Charges::default()
                        })
                        .map_err(|_| Reason::Budget)
                },
            )
    }
    pub fn layout_edges(&self, count: usize) -> Result<(), Reason> {
        self.admission
            .as_ref()
            .filter(|meter| meter.is_transfer())
            .map_or_else(
                || self.edges(count),
                |meter| {
                    meter
                        .transfer_charge(crate::meter::Charges {
                            edges: count,
                            work: u64::try_from(count).unwrap_or(u64::MAX),
                            ..crate::meter::Charges::default()
                        })
                        .map_err(|_| Reason::Budget)
                },
            )
    }
    pub fn layout_pay(&self, units: u64) -> Result<(), Reason> {
        let Some(meter) =
            self.admission.as_ref().filter(|meter| meter.is_transfer())
        else {
            return self.pay(units);
        };
        meter
            .transfer_charge(crate::meter::Charges {
                work: units,
                ..crate::meter::Charges::default()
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
    pub const fn spent(&self) -> u64 {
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
pub fn materialize(
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    tables: &hir::Tables,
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
pub fn materialize_bound<'a>(
    ty: &'a Type,
    bindings: &[(usize, &'a Type)],
    tables: &'a hir::Tables,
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

fn fixed_session<'a>(
    ty: &'a Type,
    tables: &'a hir::Tables,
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
    environment: (&[(usize, &'a Type)], &'a hir::Tables),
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

pub fn equal(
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

pub fn equal_current(a: &Type, b: &Type, work: &Work) -> Result<bool, Reason> {
    equal(a, b, work, &mut |a, b| a == b)
}

pub fn substitute_bindings(
    ty: &Type,
    bindings: &[(usize, Type)],
    tables: &hir::Tables,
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

pub mod predicate {
    use super::{hir, materialize_bound, Box, Forest, Reason, Work};
    use alloc::vec;

    #[derive(Clone, Copy)]
    enum PredicateShape {
        All,
        Any,
        Function,
        Not,
    }
    enum PredicateCopy<'a> {
        Read(&'a hir::Predicate),
        Finish(PredicateShape, usize),
    }

    /// Exact predicate syntax copy. This never substitutes a creator parameter or Session.
    #[expect(
        clippy::too_many_lines,
        reason = "one worklist copy with an arm per predicate variant"
    )]
    pub fn copy_predicate(
        predicate: &hir::Predicate,
        tables: &hir::Tables,
        work: &Work,
    ) -> Result<crate::hir::owned::Predicates, Reason> {
        use crate::hir::owned::Predicates;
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
                        hir::Predicate::All(parts)
                        | hir::Predicate::Any(parts) => {
                            work.pay(
                                u64::try_from(parts.len()).unwrap_or(u64::MAX),
                            )?;
                            let shape = if matches!(
                                predicate,
                                hir::Predicate::All(_)
                            ) {
                                PredicateShape::All
                            } else {
                                PredicateShape::Any
                            };
                            work.edges(
                                parts
                                    .len()
                                    .checked_add(1)
                                    .ok_or(Reason::Budget)?,
                            )?;
                            jobs.push(PredicateCopy::Finish(
                                shape,
                                parts.len(),
                            ));
                            jobs.extend(
                                parts.iter().rev().map(PredicateCopy::Read),
                            );
                        }
                        hir::Predicate::Function { parameter, result } => {
                            work.edges(3)?;
                            work.pay(2)?;
                            jobs.push(PredicateCopy::Finish(
                                PredicateShape::Function,
                                2,
                            ));
                            jobs.push(PredicateCopy::Read(result));
                            jobs.push(PredicateCopy::Read(parameter));
                        }
                        hir::Predicate::Not(inner) => {
                            work.pay(1)?;
                            work.edges(2)?;
                            jobs.push(PredicateCopy::Finish(
                                PredicateShape::Not,
                                1,
                            ));
                            jobs.push(PredicateCopy::Read(inner));
                        }
                        hir::Predicate::Nonzero { when_integer } => {
                            work.pay(1)?;
                            done.0.push(hir::Predicate::Nonzero {
                                when_integer: *when_integer,
                            });
                        }
                        hir::Predicate::Test { index, meanings } => {
                            work.pay(
                                u64::try_from(meanings.len())
                                    .unwrap_or(u64::MAX),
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
                                copied.0.push(
                                    one.0.pop().expect("raw predicate type"),
                                );
                            }
                            work.pay(1)?;
                            done.0.push(hir::Predicate::Test {
                                index: *index,
                                meanings: core::mem::take(&mut copied.0),
                            });
                        }
                    }
                }
                PredicateCopy::Finish(shape, count) => {
                    let mut parts = done.0.split_off(done.0.len() - count);
                    let copied = match shape {
                        PredicateShape::All => hir::Predicate::All(parts),
                        PredicateShape::Any => hir::Predicate::Any(parts),
                        PredicateShape::Function => {
                            let result = parts.pop().expect("predicate result");
                            let parameter =
                                parts.pop().expect("predicate parameter");
                            hir::Predicate::Function {
                                parameter: Box::new(parameter),
                                result: Box::new(result),
                            }
                        }
                        PredicateShape::Not => hir::Predicate::Not(Box::new(
                            parts.pop().expect("predicate part"),
                        )),
                    };
                    done.0.push(copied);
                }
            }
        }
        Ok(done)
    }
}

pub fn types_equal(
    a: &Type,
    b: &Type,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    equal_current(a, b, &Work::bounded(Rc::clone(meter)))
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

/// Preserve raw session slots while copying syntax; semantic substitution belongs
/// to the event's immutable catalog, not to a producer snapshot copy.
pub fn copy_type(ty: &Type, meter: &Rc<RunMeter>) -> Result<Forest, RunBound> {
    let work = Work::bounded(Rc::clone(meter));
    materialize(ty, &[], &[], &hir::Tables::default(), &work, &mut Ok)
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn project_type(
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    tables: &hir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<Forest, RunBound> {
    let work = Work::bounded(Rc::clone(meter));
    materialize(ty, parameters, arguments, tables, &work, &mut Ok)
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn bound_type(
    ty: &Type,
    bindings: &[(usize, Type)],
    meter: &Rc<RunMeter>,
) -> Result<Type, RunBound> {
    substitute_bindings(
        ty,
        bindings,
        &hir::Tables::default(),
        &Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn predicates_equal(
    a: &hir::Predicate,
    b: &hir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    use hir::Predicate as P;
    let work = Work::bounded(Rc::clone(meter));
    let result = (|| {
        work.edges(1)?;
        let mut pending = alloc::vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            work.nodes(1)?;
            work.proof(1)?;
            match (a, b) {
                (
                    P::Nonzero { when_integer: a },
                    P::Nonzero { when_integer: b },
                ) if a == b => {}
                (P::All(a), P::All(b)) | (P::Any(a), P::Any(b)) => {
                    if a.len() != b.len() {
                        return Ok(false);
                    }
                    work.edges(a.len())?;
                    work.proof(u64::try_from(a.len()).unwrap_or(u64::MAX))?;
                    pending.extend(a.iter().zip(b).rev());
                }
                (
                    P::Function {
                        parameter: a,
                        result: x,
                    },
                    P::Function {
                        parameter: b,
                        result: y,
                    },
                ) => {
                    work.edges(2)?;
                    pending.push((x, y));
                    pending.push((a, b));
                }
                (P::Not(a), P::Not(b)) => {
                    work.edges(1)?;
                    pending.push((a, b));
                }
                (
                    P::Test {
                        index: a,
                        meanings: x,
                    },
                    P::Test {
                        index: b,
                        meanings: y,
                    },
                ) => {
                    if a != b || x.len() != y.len() {
                        return Ok(false);
                    }
                    work.proof(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                    for (a, b) in x.iter().zip(y) {
                        if !equal_current(a, b, &work)? {
                            return Ok(false);
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok::<_, crate::value::Reason>(true)
    })();
    result.map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn copy_predicate(
    predicate: &hir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<crate::hir::owned::Predicates, RunBound> {
    let work = Work::bounded(Rc::clone(meter));
    predicate::copy_predicate(predicate, &hir::Tables::default(), &work)
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

#[cfg(test)]
mod tests;
