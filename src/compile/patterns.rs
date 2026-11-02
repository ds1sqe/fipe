//! Arm lists: a decision tree of switches and tests over the spots,
//! each arm's body lowered once. The columns' switches are in `cases`,
//! their literal and gate tests in `columns`, the parts of a composite
//! value and the irrefutable binds in `parts`.
use super::{builder::Builder, parts::Shape, Lowering};
use crate::{
    ir::{self, Pattern, PatternKind, Type},
    mir::{Operand, Rvalue, Terminator},
};
use alloc::vec::Vec;

/// An arm still possible at a point of the tree: the tests left, in
/// column order, and which arm it is.
#[derive(Clone)]
pub(super) struct Row<'a> {
    pub(super) tests: Vec<(Operand, &'a Pattern)>,
    pub(super) arm: usize,
}

impl Row<'_> {
    pub(super) fn copied(
        &self,
        lowering: &Lowering<'_>,
    ) -> super::Lowered<Self> {
        lowering.charge(
            1,
            self.tests.len(),
            u64::try_from(self.tests.len()).unwrap_or(u64::MAX),
        )?;
        Ok(self.clone())
    }
}

/// The arm list under lowering and each arm's body block, built once.
pub(super) struct Match<'a> {
    pub(super) node: usize,
    pub(super) arms: &'a [ir::Arm],
    pub(super) bodies: Vec<Option<usize>>,
    pending: Vec<Decision<'a>>,
}

pub(super) enum Decision<'a> {
    Rows {
        block: usize,
        rows: Vec<Row<'a>>,
        miss: Option<usize>,
    },
    Arm {
        block: usize,
        arm: usize,
    },
    Branches(super::cases::Branches<'a>),
}

/// A switch under construction: what it reads, the place its cases
/// specialize, the keys in order, and whether they leave no other.
pub(super) struct Cases {
    pub(super) value: Operand,
    pub(super) place: Operand,
    pub(super) ty: crate::value::resource::Forest,
    pub(super) keys: Vec<usize>,
    pub(super) covered: bool,
}

/// `Bool`'s `True` and `False` constructors: by the unit's layout, or
/// by the prelude's declaration order when the unit never constructed
/// or matched a `Bool` and the checker left the layout empty.
pub(super) fn true_false(
    tables: &ir::Tables,
    meaning: usize,
) -> (usize, usize) {
    let layout = &tables.meanings[meaning].constructors;
    if layout.is_empty() {
        return (0, 1);
    }
    let constructor = |label: &str| {
        layout
            .iter()
            .position(|constructor| constructor.label == label)
            .expect("Bool's constructors")
    };
    (constructor("True"), constructor("False"))
}

impl Lowering<'_> {
    pub(super) fn result_meaning(
        &self,
        mut ty: &Type,
    ) -> super::Lowered<usize> {
        loop {
            self.charge(1, 0, 1)?;
            match ty {
                Type::Function { result, .. } => ty = result,
                Type::Meaning { index, .. } => return Ok(*index),
                other => unreachable!("a meaning, found {other:?}"),
            }
        }
    }
}

const fn irrefutable(pattern: &Pattern) -> bool {
    matches!(pattern.kind, PatternKind::Any | PatternKind::Slot(_))
}

/// Replace the test at `place` by `with`, keeping column order.
pub(super) fn replace<'a>(
    tests: &mut Vec<(Operand, &'a Pattern)>,
    place: Operand,
    with: Vec<(Operand, &'a Pattern)>,
    lowering: &Lowering<'_>,
) -> super::Lowered<()> {
    let shifts = tests
        .len()
        .checked_mul(
            with.len()
                .checked_add(1)
                .ok_or(crate::admission::RunBound::Work)?,
        )
        .and_then(|n| n.checked_add(tests.len()))
        .ok_or(crate::admission::RunBound::Work)?;
    lowering.charge(
        0,
        with.len(),
        u64::try_from(shifts).unwrap_or(u64::MAX),
    )?;
    let index = tests
        .iter()
        .position(|(at, _)| *at == place)
        .expect("a row tests the place");
    tests.remove(index);
    for (offset, test) in with.into_iter().enumerate() {
        tests.insert(index + offset, test);
    }
    Ok(())
}

/// Build a function body from its arms; into `reserved` for a definition.
pub(super) fn build_function<'a>(
    lowering: &mut Lowering<'a>,
    node: usize,
    hidden: &[usize],
    captures: &[usize],
    arms: &'a [ir::Arm],
    reserved: Option<usize>,
    recursive: Option<usize>,
) -> super::Lowered<usize> {
    Ok({
        let arity = arms.first().map_or(0, |arm| arm.patterns.len());
        let row_edges = arity
            .checked_add(1)
            .and_then(|n| n.checked_mul(arms.len()))
            .and_then(|n| n.checked_add(arity))
            .ok_or(crate::admission::RunBound::Edges)?;
        lowering.charge(
            arms.len(),
            row_edges,
            u64::try_from(row_edges).unwrap_or(u64::MAX),
        )?;
        let (spots, result) =
            lowering.signature(&lowering.tables.nodes[node].ty, arity)?;
        let mut builder = Builder::new(
            lowering,
            node,
            result,
            hidden.to_vec(),
            captures.to_vec(),
        )?;
        let plain = match arms {
            [arm] => {
                arm.guard.is_none() && arm.patterns.iter().all(irrefutable)
            }
            _ => false,
        };
        if plain {
            let arm = &arms[0];
            for (pattern, ty) in arm.patterns.iter().zip(spots) {
                let slot = match &pattern.kind {
                    PatternKind::Slot(slot) => Some(*slot),
                    _ => None,
                };
                builder.spot(slot, ty)?;
            }
            builder.recursive_closure(recursive, reserved, node)?;
            builder.lower_to(arm.body, Some(0))?;
            builder.terminate(Terminator::Return, node)?;
            return Ok(builder.finish(reserved)?);
        }
        let places: Vec<Operand> = spots
            .into_iter()
            .map(|ty| builder.spot(None, ty).map(Operand::Local))
            .collect::<super::Lowered<Vec<_>>>()?;
        builder.recursive_closure(recursive, reserved, node)?;
        let rows = arms
            .iter()
            .enumerate()
            .map(|(arm, written)| Row {
                tests: places.iter().copied().zip(&written.patterns).collect(),
                arm,
            })
            .collect();
        let mut context = Match {
            node,
            arms,
            bodies: alloc::vec![None; arms.len()],
            pending: Vec::new(),
        };
        builder.decide(rows, None, &mut context)?;
        builder.finish(reserved)?
    })
}

impl<'a> Builder<'_, 'a> {
    /// Re-create self from external captures; never capture its uninitialized slot.
    fn recursive_closure(
        &mut self,
        recursive: Option<usize>,
        reserved: Option<usize>,
        node: usize,
    ) -> super::Lowered<()> {
        Ok({
            if let Some(slot) = recursive {
                let local = self.slot_local(slot)?;
                self.assign(
                    local,
                    Rvalue::Closure {
                        body: reserved.expect("recursive body reserved"),
                        captures: (0..self.captured.len())
                            .map(Operand::Capture)
                            .collect(),
                        meanings: self.inherited()?,
                    },
                    node,
                )?;
            }
        })
    }

    /// A branch on `Bool`: `True` to `pass`, `False` to `fail`.
    pub(super) fn switch_bool(
        &mut self,
        value: Operand,
        meaning: usize,
        pass: usize,
        fail: usize,
        node: usize,
    ) -> super::Lowered<()> {
        Ok({
            let (yes, no) = true_false(self.tables(), meaning);
            self.terminate(
                Terminator::Switch {
                    value,
                    cases: alloc::vec![(yes, pass), (no, fail)],
                    otherwise: None,
                },
                node,
            )?;
        })
    }

    /// A block no run reaches, or the given miss.
    pub(super) fn miss_block(
        &mut self,
        miss: Option<usize>,
        node: usize,
    ) -> super::Lowered<usize> {
        Ok({
            match miss {
                Some(miss) => miss,
                None => {
                    let saved = self.current;
                    let block = self.open(node)?;
                    self.switch_to(block);
                    self.terminate(Terminator::Unreachable, node)?;
                    self.switch_to(saved);
                    block
                }
            }
        })
    }

    /// Bind each slot pattern to its place.
    fn binds(
        &mut self,
        tests: &[(Operand, &Pattern)],
        node: usize,
    ) -> super::Lowered<()> {
        Ok({
            for (place, pattern) in tests {
                match &pattern.kind {
                    PatternKind::Any => (),
                    PatternKind::Slot(slot) => {
                        let local = self.slot_local(*slot)?;
                        self.assign(local, Rvalue::Use(*place), node)?;
                    }
                    other => unreachable!("a test left to bind: {other:?}"),
                }
            }
        })
    }

    /// An arm's body block, lowered once.
    fn arm_body(
        &mut self,
        arms: &mut Match<'a>,
        arm: usize,
    ) -> super::Lowered<usize> {
        Ok({
            if let Some(block) = arms.bodies[arm] {
                return Ok(block);
            }
            let saved = self.current;
            let block = self.open(arms.node)?;
            arms.bodies[arm] = Some(block);
            self.switch_to(block);
            self.lower_to(arms.arms[arm].body, Some(0))?;
            self.terminate(Terminator::Return, arms.node)?;
            self.switch_to(saved);
            block
        })
    }

    /// The tree for the rows still possible, in the current block; a
    /// row that fails every test goes to `miss`.
    pub(super) fn enqueue(
        &mut self,
        decision: Decision<'a>,
        arms: &mut Match<'a>,
    ) -> super::Lowered<()> {
        self.lowering.charge(1, 1, 1)?;
        arms.pending.push(decision);
        Ok(())
    }
    pub(super) fn schedule(
        &mut self,
        rows: Vec<Row<'a>>,
        miss: Option<usize>,
        arms: &mut Match<'a>,
    ) -> super::Lowered<()> {
        self.enqueue(
            Decision::Rows {
                block: self.current,
                rows,
                miss,
            },
            arms,
        )
    }
    pub(super) fn decide(
        &mut self,
        rows: Vec<Row<'a>>,
        miss: Option<usize>,
        arms: &mut Match<'a>,
    ) -> super::Lowered<()> {
        self.schedule(rows, miss, arms)?;
        while !arms.pending.is_empty() {
            self.lowering.charge(1, 0, 1)?;
            match arms.pending.pop().expect("pending decision") {
                Decision::Rows { block, rows, miss } => {
                    self.switch_to(block);
                    self.decide_one(rows, miss, arms)?;
                }
                Decision::Arm { block, arm } => {
                    self.switch_to(block);
                    let body = self.arm_body(arms, arm)?;
                    self.terminate(Terminator::Goto(body), arms.node)?;
                }
                Decision::Branches(branches) => {
                    self.resume_branches(branches, arms)?
                }
            }
        }
        Ok(())
    }

    fn decide_one(
        &mut self,
        mut rows: Vec<Row<'a>>,
        miss: Option<usize>,
        arms: &mut Match<'a>,
    ) -> super::Lowered<()> {
        Ok({
            let node = arms.node;
            let Some(first) = rows.first() else {
                match miss {
                    Some(block) => {
                        self.terminate(Terminator::Goto(block), node)?
                    }
                    None => self.terminate(Terminator::Unreachable, node)?,
                }
                return Ok(());
            };
            self.lowering.charge(
                0,
                0,
                u64::try_from(first.tests.len()).unwrap_or(u64::MAX),
            )?;
            let Some(column) = first
                .tests
                .iter()
                .position(|(_, pattern)| !irrefutable(pattern))
            else {
                let row = rows.remove(0);
                self.binds(&row.tests, node)?;
                if let Some(guard) = arms.arms[row.arm].guard {
                    let value = self.lower(guard)?;
                    let meaning = self
                        .lowering
                        .result_meaning(&self.tables().nodes[guard].ty)?;
                    let pass = self.open(node)?;
                    let fail = self.open(node)?;
                    self.switch_bool(value, meaning, pass, fail, node)?;
                    self.enqueue(
                        Decision::Arm {
                            block: pass,
                            arm: row.arm,
                        },
                        arms,
                    )?;
                    self.switch_to(fail);
                    self.schedule(rows, miss, arms)?;
                    return Ok(());
                }
                let body = self.arm_body(arms, row.arm)?;
                self.terminate(Terminator::Goto(body), node)?;
                return Ok(());
            };
            let (place, pattern) = first.tests[column];
            let ty = self.place_type(place)?;
            let tables = self.tables();
            match &pattern.kind {
                PatternKind::Tuple(_) => {
                    self.expand_column(rows, place, Shape::Tuple, miss, arms)?;
                }
                PatternKind::List(_)
                    if matches!(&ty.0[0], Type::Array { .. }) =>
                {
                    self.expand_column(rows, place, Shape::Array, miss, arms)?;
                }
                PatternKind::List(_) => {
                    self.length_column(rows, place, miss, arms)?;
                }
                PatternKind::Constructor {
                    meaning,
                    constructor,
                    ..
                }
                | PatternKind::Record {
                    meaning,
                    constructor,
                    ..
                } if tables.meanings[*meaning].constructors.len() == 1 => {
                    let shape = Shape::Record {
                        meaning: *meaning,
                        constructor: *constructor,
                    };
                    self.expand_column(rows, place, shape, miss, arms)?;
                }
                PatternKind::Constructor { .. }
                | PatternKind::Record { .. }
                | PatternKind::Side { .. }
                | PatternKind::Tag { .. } => {
                    self.switch_column(rows, place, miss, arms)?;
                }
                PatternKind::Literal { .. } => {
                    self.literal_column(&rows, place, miss, arms)?;
                }
                PatternKind::Gate { .. } => {
                    self.gate_column(&rows, place, miss, arms)?;
                }
                PatternKind::Any | PatternKind::Slot(_) => unreachable!(),
            }
        })
    }

    /// The pattern a row tests at `place`, if any.
    pub(super) fn at(
        &self,
        row: &Row<'a>,
        place: Operand,
    ) -> super::Lowered<Option<&'a Pattern>> {
        self.lowering.charge(
            0,
            0,
            u64::try_from(row.tests.len()).unwrap_or(u64::MAX),
        )?;
        Ok(row
            .tests
            .iter()
            .find(|(at, _)| *at == place)
            .map(|(_, pattern)| *pattern))
    }
    pub(super) fn passes(
        &self,
        row: &Row<'a>,
        place: Operand,
    ) -> super::Lowered<bool> {
        Ok(self.at(row, place)?.is_none_or(irrefutable))
    }
}
