//! Equality, order, display and defaults of any value by its tag,
//! walking with an explicit work stack: the derived members, and the
//! pure fallback when no meaning on the walk has a written member.
use super::{Prelude, Reason, Record, Value};
use crate::ir;
use alloc::{rc::Rc, string::String, vec::Vec};
use core::cmp::Ordering;

/// The children of two values of one shape, or `None` when they differ
/// at this node; `Some(empty)` when they are equal leaves.
fn pairs<'a>(
    a: &'a Value,
    b: &'a Value,
) -> Option<Vec<(&'a Value, &'a Value)>> {
    match (a, b) {
        (Value::Unit, Value::Unit) => Some(Vec::new()),
        (Value::Int(_) | Value::Big(_), Value::Int(_) | Value::Big(_)) => {
            super::arith::eq(a, b).then(Vec::new)
        }
        (Value::F32(_) | Value::F64(_), Value::F32(_) | Value::F64(_)) => {
            super::float::eq(a, b).then(Vec::new)
        }
        (Value::Text(_), Value::Text(_)) => {
            super::text::eq(a, b).then(Vec::new)
        }
        (Value::Seq(a), Value::Seq(b)) | (Value::Tuple(a), Value::Tuple(b)) => {
            (a.len() == b.len()).then(|| a.iter().zip(b.iter()).collect())
        }
        (Value::Record(a), Value::Record(b)) => (a.meaning == b.meaning
            && a.constructor == b.constructor
            && a.fields.len() == b.fields.len())
        .then(|| a.fields.iter().zip(b.fields.iter()).collect()),
        (Value::Packed(a), Value::Packed(b)) => {
            super::resource::type_equal(a.source_type(), b.source_type())
                .then(|| alloc::vec![(a.value(), b.value())])
        }
        (Value::Function(a), Value::Function(b)) => {
            Rc::ptr_eq(a, b).then(Vec::new)
        }
        (Value::Meaning(a), Value::Meaning(b)) => (a == b).then(Vec::new),
        _ => None,
    }
}

/// Structural equality: records by meaning, constructor and fields,
/// sequences and tuples by elements, numbers by value, text by bytes.
#[must_use]
pub fn eq(a: &Value, b: &Value) -> bool {
    let mut work = alloc::vec![(a, b)];
    while let Some((a, b)) = work.pop() {
        match pairs(a, b) {
            None => return false,
            Some(children) => work.extend(children.into_iter().rev()),
        }
    }
    true
}

/// Work for the order: a pair still to compare, or an order decided
/// at a node that counts once its children are equal.
enum Work<'a> {
    Pair(&'a Value, &'a Value),
    Decided(Ordering),
}

/// The order at one node, and the work its children leave: the
/// children first, then the order decided here.
fn order<'a>(a: &'a Value, b: &'a Value, work: &mut Vec<Work<'a>>) -> Ordering {
    let mut children = |a: &'a [Value], b: &'a [Value], after: Ordering| {
        work.push(Work::Decided(after));
        work.extend(
            a.iter().zip(b.iter()).rev().map(|(a, b)| Work::Pair(a, b)),
        );
        Ordering::Equal
    };
    match (a, b) {
        (Value::Int(_) | Value::Big(_), Value::Int(_) | Value::Big(_)) => {
            super::arith::cmp(a, b)
        }
        (Value::F32(_) | Value::F64(_), Value::F32(_) | Value::F64(_)) => {
            super::float::cmp(a, b)
        }
        (Value::Text(_), Value::Text(_)) => super::text::cmp(a, b),
        (Value::Seq(a), Value::Seq(b)) | (Value::Tuple(a), Value::Tuple(b)) => {
            // Elements first, in order; a shorter sequence with the same
            // prefix orders before a longer one.
            children(a, b, a.len().cmp(&b.len()))
        }
        (Value::Record(a), Value::Record(b)) => {
            match a.constructor.cmp(&b.constructor) {
                Ordering::Equal => {
                    children(&a.fields, &b.fields, Ordering::Equal)
                }
                decided => decided,
            }
        }
        (Value::Packed(a), Value::Packed(b)) => match packed_order(a, b)
            .expect("packed cmp requires homogeneous ordered sources")
        {
            Ordering::Equal => {
                work.push(Work::Pair(a.value(), b.value()));
                Ordering::Equal
            }
            decided => decided,
        },
        (Value::Unit, Value::Unit)
        | (Value::Function(_), Value::Function(_))
        | (Value::Meaning(_), Value::Meaning(_)) => Ordering::Equal,
        _ => unreachable!("values of one meaning"),
    }
}

/// Structural order: constructors by index then fields, sequences and
/// tuples element by element then by length.
#[must_use]
pub fn cmp(a: &Value, b: &Value) -> Ordering {
    let mut work = alloc::vec![Work::Pair(a, b)];
    while let Some(item) = work.pop() {
        let ordering = match item {
            Work::Decided(ordering) => ordering,
            Work::Pair(a, b) => order(a, b, &mut work),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// A piece of the display still to write: a value, as an argument or
/// not, or text already decided.
enum Piece<'a> {
    Value(&'a Value, bool),
    Text(&'a str),
}

/// The language's spelling: `Just 2`, `Point 1 2`, `[1, 2]`, `(1, "a")`,
/// `"a"`, `0.5`, `()`, a function `<function>`; a record argument that
/// has spaces is parenthesized.
///
/// # Panics
///
/// Never: unmetered display has no charge to refuse.
#[must_use]
pub fn show<'a>(value: &'a Value, tables: &'a ir::Tables) -> String {
    show_impl(value, tables, false, &mut |_| Ok(()))
        .expect("valid structural display")
}

/// The same spelling with reservations before traversal, temporary formatting,
/// and output growth. The caller supplies its preparation or event meter.
pub(crate) fn show_with<'a>(
    value: &'a Value,
    tables: &'a ir::Tables,
    charge: &mut impl FnMut(crate::admission::Charges) -> Result<(), Reason>,
) -> Result<String, Reason> {
    show_impl(value, tables, true, charge)
}
#[allow(
    clippy::too_many_lines,
    reason = "one worklist display with an arm per value variant"
)]
fn show_impl<'a>(
    value: &'a Value,
    tables: &'a ir::Tables,
    checked: bool,
    charge: &mut impl FnMut(crate::admission::Charges) -> Result<(), Reason>,
) -> Result<String, Reason> {
    use crate::admission::Charges;
    let amount = |nodes, edges, work| Charges {
        nodes,
        edges,
        work,
        ..Charges::default()
    };
    let units = |n| u64::try_from(n).map_err(|_| Reason::Budget);
    let mut out = String::new();
    charge(amount(0, 1, 0))?;
    let mut work = alloc::vec![Piece::Value(value, false)];
    while let Some(piece) = work.pop() {
        charge(amount(0, 0, 1))?;
        let (value, argument) = match piece {
            Piece::Text(text) => {
                charge(amount(0, text.len(), units(text.len())?))?;
                out.push_str(text);
                continue;
            }
            Piece::Value(value, argument) => (value, argument),
        };
        charge(amount(1, 0, 0))?;
        let text = match value {
            Value::Unit => Some("()"),
            Value::Resource(_) => Some("<resource>"),
            Value::Function(_) => Some("<function>"),
            Value::Meaning(_) => Some("<meaning>"),
            Value::Int(_)
            | Value::Big(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Text(_) => {
                // Magnitude's decimal formatter copies limbs then repeatedly
                // divides them. Reserve that quadratic upper bound first.
                let (bytes, steps) = match value {
                    Value::Big(big) => {
                        let bits = big
                            .magnitude
                            .bit_length()
                            .checked_add(1)
                            .ok_or(Reason::Budget)?;
                        let limbs = bits.div_ceil(64);
                        (
                            bits.checked_add(1).ok_or(Reason::Budget)?,
                            limbs.checked_mul(bits).ok_or(Reason::Budget)?,
                        )
                    }
                    Value::Text(text) => {
                        let bytes = text
                            .len()
                            .checked_mul(4)
                            .and_then(|n| n.checked_add(2))
                            .ok_or(Reason::Budget)?;
                        (bytes, bytes)
                    }
                    Value::Int(_) => (21, 21),
                    Value::F32(_) | Value::F64(_) => (400, 400),
                    _ => unreachable!("scalar formatting"),
                };
                // Include the temporary spelling and its copy into the output;
                // float spelling may also append its decimal suffix.
                let copies = bytes.checked_mul(3).ok_or(Reason::Budget)?;
                charge(amount(
                    0,
                    copies,
                    units(steps.checked_add(copies).ok_or(Reason::Budget)?)?,
                ))?;
                let shown = match value {
                    Value::Int(_) | Value::Big(_) => super::arith::show(value),
                    Value::F32(_) | Value::F64(_) => super::float::show(value),
                    Value::Text(_) => super::text::show(value),
                    _ => unreachable!("scalar formatting"),
                };
                out.push_str(&shown);
                None
            }
            Value::Packed(packed) => {
                charge(amount(0, 1, 0))?;
                work.push(Piece::Value(packed.value(), argument));
                None
            }
            Value::Seq(parts) | Value::Tuple(parts) => {
                let count = parts
                    .len()
                    .checked_mul(2)
                    .and_then(|n| n.checked_add(2))
                    .ok_or(Reason::Budget)?;
                charge(amount(0, count, units(count)?))?;
                let (open, close) = if matches!(value, Value::Seq(_)) {
                    ("[", "]")
                } else {
                    ("(", ")")
                };
                work.push(Piece::Text(close));
                for (index, part) in parts.iter().enumerate().rev() {
                    work.push(Piece::Value(part, false));
                    if index > 0 {
                        work.push(Piece::Text(", "));
                    }
                }
                work.push(Piece::Text(open));
                None
            }
            Value::Record(record) => {
                let meaning =
                    tables.meanings.get(record.meaning).ok_or_else(|| {
                        Reason::Host("invalid display meaning".into())
                    })?;
                // The original opaque LimitError has no constructor.
                let label = if !checked || meaning.constructors.is_empty() {
                    meaning
                        .constructors
                        .get(record.constructor)
                        .map_or(&meaning.label, |constructor| {
                            &constructor.label
                        })
                } else {
                    &meaning
                        .constructors
                        .get(record.constructor)
                        .ok_or_else(|| {
                            Reason::Host("invalid display constructor".into())
                        })?
                        .label
                };
                let count = record
                    .fields
                    .len()
                    .checked_mul(2)
                    .and_then(|n| n.checked_add(3))
                    .ok_or(Reason::Budget)?;
                charge(amount(0, count, units(count)?))?;
                let parenthesize = argument && !record.fields.is_empty();
                if parenthesize {
                    work.push(Piece::Text(")"));
                }
                for field in record.fields.iter().rev() {
                    work.push(Piece::Value(field, true));
                    work.push(Piece::Text(" "));
                }
                work.push(Piece::Text(label));
                if parenthesize {
                    work.push(Piece::Text("("));
                }
                None
            }
        };
        if let Some(text) = text {
            charge(amount(0, text.len(), units(text.len())?))?;
            out.push_str(text);
        }
    }
    Ok(out)
}

/// The leaf constructed by structural defaulting, after VM row selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DefaultLeaf {
    Unit,
    Integer,
    F32,
    F64,
    Text,
    Sequence,
    Record { meaning: usize, constructor: usize },
}

pub(crate) fn default_leaf(
    ty: &ir::Type,
    tables: &ir::Tables,
    prelude: &Prelude,
) -> Option<DefaultLeaf> {
    let index = match ty {
        ir::Type::Unit => return Some(DefaultLeaf::Unit),
        ir::Type::Meaning { index, .. } => *index,
        _ => return None,
    };
    Some(if Some(index) == prelude.integer {
        DefaultLeaf::Integer
    } else if Some(index) == prelude.f32 {
        DefaultLeaf::F32
    } else if Some(index) == prelude.f64 {
        DefaultLeaf::F64
    } else if Some(index) == prelude.string {
        DefaultLeaf::Text
    } else if [prelude.vec, prelude.deque].contains(&Some(index)) {
        DefaultLeaf::Sequence
    } else if [prelude.maybe, prelude.bool].contains(&Some(index)) {
        DefaultLeaf::Record {
            meaning: index,
            constructor: 1,
        }
    } else {
        let [constructor] = tables.meanings.get(index)?.constructors.as_slice()
        else {
            return None;
        };
        if !constructor.fields.is_empty() {
            return None;
        }
        DefaultLeaf::Record {
            meaning: index,
            constructor: 0,
        }
    })
}

/// The default of a type: `0`, `0.0`, `""`, `[]`, `Nothing`, `False`,
/// `()`, a tuple or array of defaults, a record of its fields' defaults.
///
/// # Errors
/// `Message` for a type with no default the checker could have derived,
/// which is a crate defect in disguise.
pub fn default(
    ty: &ir::Type,
    tables: &ir::Tables,
    prelude: &Prelude,
) -> Result<Value, Reason> {
    if let Some(leaf) = default_leaf(ty, tables, prelude) {
        return Ok(match leaf {
            DefaultLeaf::Unit => Value::Unit,
            DefaultLeaf::Integer => Value::Int(0),
            DefaultLeaf::F32 => Value::F32(0.0),
            DefaultLeaf::F64 => Value::F64(0.0),
            DefaultLeaf::Text => Value::text(""),
            DefaultLeaf::Sequence => Value::seq(Vec::new()),
            DefaultLeaf::Record {
                meaning,
                constructor,
            } => Value::Record(Rc::new(Record {
                meaning,
                constructor,
                fields: Vec::new(),
            })),
        });
    }
    match ty {
        ir::Type::Unit => unreachable!("classified default leaf"),
        ir::Type::Tuple(parts) => Ok(Value::Tuple(Rc::new(
            parts
                .iter()
                .map(|part| default(part, tables, prelude))
                .collect::<Result<_, _>>()?,
        ))),
        ir::Type::Array { element, length } => {
            let ir::Type::Number(length) = &**length else {
                return Err(Reason::Message(String::from(
                    "an array length is a number",
                )));
            };
            let length = usize::try_from(length.to_u64().unwrap_or(u64::MAX))
                .unwrap_or(usize::MAX);
            let element = default(element, tables, prelude)?;
            Ok(Value::seq(alloc::vec![element; length]))
        }
        ir::Type::Meaning { index, arguments } => {
            let index = *index;
            let meaning = &tables.meanings[index];
            let [constructor] = meaning.constructors.as_slice() else {
                return Err(Reason::Message(alloc::format!(
                    "{} has no default",
                    meaning.label
                )));
            };
            let fields = constructor
                .fields
                .iter()
                .map(|field| {
                    let ty =
                        field.ty.substituted(&meaning.parameters, arguments);
                    default(&ty, tables, prelude)
                })
                .collect::<Result<_, _>>()?;
            Ok(Value::Record(Rc::new(Record {
                meaning: index,
                constructor: 0,
                fields,
            })))
        }
        other => {
            Err(Reason::Message(alloc::format!("no default for {other:?}")))
        }
    }
}

/// Legacy nominal ordering, or payload ordering for one structural source.
pub(crate) fn packed_order(
    a: &super::Packed,
    b: &super::Packed,
) -> Option<Ordering> {
    match (a.source_type(), b.source_type()) {
        (
            ir::Type::Meaning { index: a, .. },
            ir::Type::Meaning { index: b, .. },
        ) => Some(a.cmp(b)),
        (a, b) if super::resource::type_equal(a, b) => Some(Ordering::Equal),
        _ => None,
    }
}

#[cfg(test)]
mod bounded_display_tests {
    use super::*;
    use crate::admission::{RunLimits, RunMeter};
    fn render(
        value: &Value,
        tables: &ir::Tables,
        meter: &RunMeter,
    ) -> Result<String, Reason> {
        show_with(value, tables, &mut |amount| {
            meter.reserve(amount).map_err(|_| Reason::Budget)
        })
    }
    #[test]
    fn metered_spelling_matches_ordinary_and_refuses_before_expansion() {
        let tables = ir::Tables::default();
        let value = Value::Tuple(Rc::new(alloc::vec![
            Value::text("a\n\"\u{7f}"),
            Value::Int(-17),
            Value::F64(0.5)
        ]));
        let meter = RunMeter::new(RunLimits::default());
        assert_eq!(
            render(&value, &tables, &meter).unwrap(),
            show(&value, &tables)
        );
        let exact = meter.charges();
        assert!(render(
            &value,
            &tables,
            &RunMeter::new(RunLimits {
                nodes: exact.nodes,
                edges: exact.edges,
                members: 0,
                work: exact.work
            })
        )
        .is_ok());
        for limits in [
            RunLimits {
                nodes: exact.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: exact.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: exact.work - 1,
                ..RunLimits::default()
            },
        ] {
            assert!(render(&value, &tables, &RunMeter::new(limits)).is_err());
        }
        let mut dag = Value::Int(1);
        for _ in 0..48 {
            dag = Value::Tuple(Rc::new(alloc::vec![dag.clone(), dag]));
        }
        assert!(render(
            &dag,
            &tables,
            &RunMeter::new(RunLimits {
                work: 256,
                ..RunLimits::default()
            })
        )
        .is_err());
        let invalid = Value::Record(Rc::new(Record {
            meaning: 0,
            constructor: 0,
            fields: Vec::new(),
        }));
        assert!(matches!(
            render(&invalid, &tables, &RunMeter::new(RunLimits::default())),
            Err(Reason::Host(_))
        ));
    }
}
