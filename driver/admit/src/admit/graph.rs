//! The admission trace's state: `Trace` with its tables (`Call`, `Context`,
//! `EnteredBy`, `StoredRoots`) and the value-source types every child module
//! reads; the children that build and read the trace are mounted here.
//! Collecting roots is not admission. The trace's memos (for example
//! `stored_roots`, `preflight_values`, and the contexts and views that `insert`
//! and `insert_view` intern) charge their lookup and insertion, so a previously
//! exact quota may now refuse; outcomes otherwise stay unchanged.
mod apply;
mod callables;
mod callbacks;
mod contexts;
mod data_only;
mod defaults;
mod dispatch;
mod fixpoint;
mod flow;
mod globals;
mod guards;
mod incomplete;
mod native_outputs;
mod native_rows;
mod roots;
mod sites;
mod source_run;
mod views;

use super::machine;
#[cfg(test)]
use crate::hir;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::{
    hir::owned::Forest,
    value::{Prelude, Value},
};
use alloc::{rc::Rc, vec::Vec};
#[cfg(test)]
use callables::CallableParts;
use contexts::{Entries, Entry};
use core::cell::OnceCell;
use defaults::{DefaultPart, DefaultSource};
pub(super) use flow::EntryFacts;
use flow::{Feasible, Predecessors};
#[cfg(test)]
use guards::GuardRoot;
#[cfg(test)]
use native_outputs::{MapLayout, NativeOutputKind};
use native_outputs::{MappedOutput, NativeOutput};
pub(super) use roots::InputRoots;
#[cfg(test)]
use source_run::Demand;
use source_run::SourceWork;
use views::CallableView;

/// An instantiated call site; requirements are compared only after graph closure.
pub(super) struct Call {
    pub(super) site: (usize, usize),
    pub(super) context: usize,
    pub(super) shape: Rc<crate::vm::shape::InvocationShape>,
    targets: Vec<usize>,
    results: Vec<CallResult>,
    pub(super) complete: bool,
    /// The trace came to rest with this call incomplete. It may wait for
    /// its own result, as in a recursion, so reads of that result no longer
    /// wait for it ([`Trace::release_waiting`]).
    released: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum CallResult {
    Body(usize),
    View(usize),
    NativeOutput(usize),
    MappedOutput(usize),
    DefaultLeaf(DefaultSource),
    DefaultPart(usize),
    /// Data-only values the graph does not enumerate ([`ValueSource::Data`]).
    Data,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AggregateKind {
    Record,
    Tuple,
    Array,
    Repeat,
    Pack,
}
impl AggregateKind {
    const fn of(value: &crate::mir::Rvalue) -> Option<Self> {
        use crate::mir::Rvalue;
        match value {
            Rvalue::Construct { .. } | Rvalue::Wrap { .. } => {
                Some(Self::Record)
            }
            Rvalue::Tuple(_) => Some(Self::Tuple),
            Rvalue::Array(_) => Some(Self::Array),
            Rvalue::Repeat { .. } => Some(Self::Repeat),
            Rvalue::Pack { .. } => Some(Self::Pack),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum ValueSource<'a> {
    Outcome {
        context: usize,
        block: usize,
        statement: usize,
        key: usize,
    },
    Value(&'a Value),
    Closure {
        context: usize,
        block: usize,
        statement: usize,
    },
    View(usize),
    NativeOutput(usize),
    MappedOutput(usize),
    DefaultLeaf(DefaultSource),
    DefaultPart(usize),
    Dispatch {
        context: usize,
        block: usize,
        member: usize,
        row: usize,
        body: usize,
    },
    Aggregate {
        kind: AggregateKind,
        context: usize,
        block: usize,
        statement: usize,
    },
    /// Data-only values ([`Trace::data_only`]) the graph does not
    /// enumerate, such as a Host reply's: they hold no callable, and a
    /// native that walks them enters its callback with this argument.
    Data,
}
impl PartialEq for ValueSource<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Data, Self::Data) => true,
            (Self::View(a), Self::View(b))
            | (Self::NativeOutput(a), Self::NativeOutput(b))
            | (Self::MappedOutput(a), Self::MappedOutput(b))
            | (Self::DefaultPart(a), Self::DefaultPart(b)) => a == b,
            (Self::DefaultLeaf(a), Self::DefaultLeaf(b)) => a == b,
            (
                Self::Dispatch {
                    context: a0,
                    block: a1,
                    member: a2,
                    row: a3,
                    body: a4,
                },
                Self::Dispatch {
                    context: b0,
                    block: b1,
                    member: b2,
                    row: b3,
                    body: b4,
                },
            ) => (a0, a1, a2, a3, a4) == (b0, b1, b2, b3, b4),
            (
                Self::Value(Value::Function(a)),
                Self::Value(Value::Function(b)),
            ) => Rc::ptr_eq(a, b),
            (Self::Value(a), Self::Value(b)) => core::ptr::eq(*a, *b),
            (
                Self::Outcome {
                    context: a0,
                    block: a1,
                    statement: a2,
                    key: a3,
                },
                Self::Outcome {
                    context: b0,
                    block: b1,
                    statement: b2,
                    key: b3,
                },
            ) => (a0, a1, a2, a3) == (b0, b1, b2, b3),
            (
                Self::Closure {
                    context: a0,
                    block: a1,
                    statement: a2,
                },
                Self::Closure {
                    context: b0,
                    block: b1,
                    statement: b2,
                },
            ) => (a0, a1, a2) == (b0, b1, b2),
            (
                Self::Aggregate {
                    kind: a0,
                    context: a1,
                    block: a2,
                    statement: a3,
                },
                Self::Aggregate {
                    kind: b0,
                    context: b1,
                    block: b2,
                    statement: b3,
                },
            ) => (a0, a1, a2, a3) == (b0, b1, b2, b3),
            _ => false,
        }
    }
}
impl Eq for ValueSource<'_> {}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OperandUse {
    default: Option<usize>,
    context: usize,
    block: usize,
    before: usize,
    operand: crate::mir::Operand,
    fields: Vec<usize>,
}
impl OperandUse {
    fn visit(
        &self,
        goal: usize,
        reads: &mut alloc::collections::VecDeque<(usize, Self)>,
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        use core::cmp::Ordering;
        let comparison = u64::try_from(self.fields.len())
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| meter.refuse(RunBound::Work))?;
        let mut left = 0;
        let mut right = reads.len();
        while left < right {
            let mid = left + (right - left) / 2;
            let (owner, read) = &reads[mid];
            meter.work(comparison)?;
            match (goal, self).cmp(&(*owner, read)) {
                Ordering::Less => right = mid,
                Ordering::Greater => left = mid + 1,
                Ordering::Equal => return Ok(false),
            }
        }
        // A deque shifts the shorter side to open the new slot.
        let moved = left.min(reads.len() - left);
        meter.work(
            u64::try_from(moved).map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        SourceWork::reserve(self.fields.len(), meter)?;
        reads.insert(left, (goal, self.clone()));
        Ok(true)
    }
}

#[derive(PartialEq, Eq)]
enum ArgumentSource<'a> {
    Operand(OperandUse),
    Sources(Vec<ValueSource<'a>>),
}

impl ArgumentSource<'_> {
    fn same(
        a: Option<&Self>,
        b: Option<&Self>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        let extent = match b {
            Some(Self::Operand(item)) => item.fields.len(),
            Some(Self::Sources(sources)) => sources.len(),
            None => 0,
        };
        meter.work(
            u64::try_from(extent)
                .map_err(|_| meter.refuse(RunBound::Work))?
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Work))?,
        )?;
        Ok(match (a, b) {
            (Some(Self::Sources(a)), Some(Self::Sources(b))) => {
                let mut same = a.len() == b.len();
                if same {
                    for source in b {
                        meter.work(
                            u64::try_from(a.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        if !a.contains(source) {
                            same = false;
                            break;
                        }
                    }
                }
                same
            }
            _ => a == b,
        })
    }
    fn copied(&self, meter: &Rc<RunMeter>) -> Result<Self, super::RunBound> {
        let extent = match self {
            Self::Operand(value) => value.fields.len(),
            Self::Sources(values) => values.len(),
        };
        meter.nodes(1)?;
        meter.edges(extent)?;
        meter.work(
            u64::try_from(extent)
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        Ok(match self {
            Self::Operand(value) => Self::Operand(value.clone()),
            Self::Sources(values) => Self::Sources(values.clone()),
        })
    }
}

// Keep the transfer proof's logical scratch slot large enough for its owned
// work items; child arrays receive their own edge/work reservations.
const _: () = {
    use core::mem::size_of;
    let slot = crate::meter::TRANSFER_SCRATCH_SLOT;
    assert!(size_of::<SourceWork<'static>>() <= slot);
    assert!(size_of::<Context<'static>>() <= slot);
    assert!(size_of::<Call>() <= slot);
    assert!(size_of::<CallableView<'static>>() <= slot);
    assert!(size_of::<ValueSource<'static>>() <= slot);
    assert!(size_of::<DefaultPart<'static>>() <= slot);
};

pub(super) struct Trace<'a> {
    predecessors: Option<OnceCell<Predecessors>>,
    program: &'a crate::mir::Program,
    pub(super) contexts: Vec<Context<'a>>,
    pub(super) calls: Vec<Call>,
    views: Vec<CallableView<'a>>,
    guard_entries: Vec<(usize, usize)>,
    outputs: Vec<NativeOutput<'a>>,
    mapped_outputs: Vec<MappedOutput<'a>>,
    defaults: Vec<DefaultPart<'a>>,
    shapes: &'a [Option<Rc<crate::mir::shape::BodyShape>>],
    machine: Option<&'a crate::vm::Machine>,
    prepared: Option<&'a machine::PreparedProgram>,
    facts: Option<Rc<EntryFacts>>,
    prelude: Rc<Prelude>,
    /// The input main's last line is applied to, and whether that
    /// application's targets are all known.
    input: Option<&'a Value>,
    input_complete: bool,
    /// Contexts of the input's and replies' callables: code the run may
    /// enter from outside the traced calls.
    roots: Vec<usize>,
    /// Global initializers a context's reads may run: (reader, initializer).
    global_entries: Vec<(usize, usize)>,
    /// Sites that run code the graph does not model: (context, site).
    unmodeled: Vec<(usize, Locator)>,
    /// `Admit` sites whose callee had no complete source when a pass read
    /// it: (context, (body, block, statement), still open). Every pass
    /// reads every site again, so a site a later pass completes is closed.
    unadmitted: Vec<(usize, (usize, usize, usize), bool)>,
    /// The contexts main's result is applied to the input in: code that
    /// runs only once main has returned.
    applied: Vec<usize>,
    /// Contexts that read a global main stores as main stored it
    /// ([`Self::stored_by_main`]); each must run only after main returned.
    stored_reads: Vec<usize>,
    /// Members a walk may select by the tag of a packed value, whose rows
    /// no static type names ([`Self::packed_walk`]).
    packed: Vec<&'static str>,
    /// Successful VM preflights only. These authentic values stay immutably
    /// borrowed with this proof's program, including each packed view's types.
    preflight_values: Vec<&'a Value>,
    stored_roots: Vec<StoredRoots<'a>>,
    /// The context a pass visits: the maker of the contexts it inserts.
    visiting: Option<usize>,
    /// The block of it that the pass visits.
    block: Option<usize>,
    /// How many entries were joined to a context ([`Self::join`]).
    joined: usize,
    /// Whether a call of running code joins the running one.
    joining: bool,
}

/// Successful value/type validation and retention under this proof's owners.
struct StoredRoots<'a> {
    value: &'a Value,
    expected: Forest,
}
/// A witness of possible entry in this proof. Staging code creates no witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnteredBy {
    Run,
    Root,
    Global(usize),
    Call(usize),
    Predicate(usize),
}
pub(super) struct Context<'a> {
    pub(super) entered_by: Option<EnteredBy>,
    pub(super) returned_complete: bool,
    feasible: Rc<Feasible>,
    // Validated source/target schemas depend only on this context and copy site.
    outcome_copies: core::cell::RefCell<Vec<(usize, usize, Rc<Forest>)>>,
    pub(super) body: usize,
    pub(super) meanings: Rc<Forest>,
    entries: Entries<'a>,
    /// The contexts whose visits made this one and joined entries to it;
    /// `None` is the run itself.
    makers: Vec<Option<usize>>,
    /// The block whose visit made it.
    site: Option<usize>,
    /// Whether it was made for code that nothing runs where it stands: the
    /// code a value keeps, and all that such code calls or tests.
    ///
    /// In `[f, g] | map (x => count 2 x)` the function given to `map` is
    /// traced as kept code, with an `x` nobody knows, and again as `map`
    /// calls it, with `f` and `g`. The first only tells what the function
    /// holds. If both shared a context of `count`, a recursion in it would
    /// hand the unknown `x` to the calls that do run, and refuse them.
    ///
    /// The mark is set when the context is made and never changes. From a
    /// context to its makers it goes from idle to not at most once.
    /// So the joining that ends a recursion ends it on both sides, and a way
    /// of makers is at most about twice as long. The number of contexts has
    /// no such factor, as an entry names the contexts its values come from.
    idle: bool,
}
/// The error a trace step returns when the trace or the program it reads is
/// not as the step expects.
fn invalid() -> RunError {
    RunError::InvalidReference {
        at: Locator::default(),
    }
}
#[cfg(test)]
fn borrowed_values<'a>(
    program: &'a crate::mir::Program,
    body_index: usize,
    query: OperandUse,
    origin: Option<&'a Value>,
    references: &[(usize, usize)],
    meter: &Rc<RunMeter>,
) -> Result<Vec<&'a Value>, RunError> {
    let mut arguments = Vec::new();
    if let Some(Value::Function(closure)) = origin {
        meter.nodes(1)?;
        meter.edges(closure.filled.len())?;
        for value in &closure.filled {
            meter.nodes(1)?;
            meter.edges(1)?;
            arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                ValueSource::Value(value)
            ])));
        }
    }
    let mut trace = Trace {
        predecessors: None,
        program,
        contexts: alloc::vec![Context {
            entered_by: None,
            returned_complete: false,
            outcome_copies: core::cell::RefCell::default(),
            feasible: Rc::new(Feasible::build(
                program,
                &[],
                &[],
                body_index,
                None,
                meter
            )?),
            body: body_index,
            meanings: Rc::new(Forest::default()),
            entries: Entries::new(Entry {
                origin: origin.map(ValueSource::Value),
                arguments,
            }),
            makers: Vec::new(),
            site: None,
            idle: false,
        }],
        calls: Vec::new(),
        views: Vec::new(),
        guard_entries: Vec::new(),
        outputs: Vec::new(),
        mapped_outputs: Vec::new(),
        defaults: Vec::new(),
        shapes: &[],
        machine: None,
        prepared: None,
        facts: None,
        prelude: machine::checked_prelude(&program.tables.borrow(), meter)?,
        input: None,
        input_complete: true,
        roots: Vec::new(),
        global_entries: Vec::new(),
        unmodeled: Vec::new(),
        unadmitted: Vec::new(),
        applied: Vec::new(),
        stored_reads: Vec::new(),
        packed: Vec::new(),
        preflight_values: Vec::new(),
        stored_roots: Vec::new(),
        visiting: None,
        block: None,
        joined: 0,
        joining: true,
    };
    let (sources, _complete) =
        trace.sources(program, references, query, meter)?;
    Ok(sources
        .into_iter()
        .filter_map(|source| {
            if let ValueSource::Value(value) = source {
                Some(value)
            } else {
                None
            }
        })
        .collect())
}
#[cfg(test)]
mod tests;

#[cfg(test)]
mod feasibility_tests;
