use super::{ir, Forest, Rc, RunBound, RunMeter, Type};

pub fn types_equal(
    a: &Type,
    b: &Type,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    super::resource::equal_current(
        a,
        b,
        &super::resource::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

/// Preserve raw session slots while copying syntax; semantic substitution belongs
/// to the event's immutable catalog, not to a producer snapshot copy.
pub fn copy_type(ty: &Type, meter: &Rc<RunMeter>) -> Result<Forest, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::resource::materialize(
        ty,
        &[],
        &[],
        &ir::Tables::default(),
        &work,
        &mut Ok,
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn project_type(
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<Forest, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::resource::materialize(
        ty, parameters, arguments, tables, &work, &mut Ok,
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn bound_type(
    ty: &Type,
    bindings: &[(usize, Type)],
    meter: &Rc<RunMeter>,
) -> Result<Type, RunBound> {
    super::resource::substitute_bindings(
        ty,
        bindings,
        &ir::Tables::default(),
        &super::resource::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn predicates_equal(
    a: &ir::Predicate,
    b: &ir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    use ir::Predicate as P;
    let work = super::resource::Work::bounded(Rc::clone(meter));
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
                        if !super::resource::equal_current(a, b, &work)? {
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
    predicate: &ir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<crate::value::resource::Predicates, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::resource::copy_predicate(predicate, &ir::Tables::default(), &work)
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}
