//! Literals: a prelude reader's value is prepared now; another reader
//! runs on the written form.
use super::{
    builder::Builder,
    calls::{Arguments, Target},
};
use crate::{
    hir,
    mir::{dispatch, Operand},
    token::Magnitude,
    value::{BigInt, Record, Value},
};
use alloc::{format, rc::Rc, string::String};

impl Builder<'_, '_> {
    /// A literal node, counted by the caller.
    pub(super) fn literal(
        &mut self,
        node: usize,
        form: &hir::Form,
        reader: Option<usize>,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            self.literal_form(form, true)?;
            let tables = self.tables();
            let prepared = reader.map_or_else(
                || Some(plain(form)),
                |reader| self.prepared(reader, form),
            );
            if let Some(value) = prepared {
                let constant = self.lowering.constant(value)?;
                return self.place(Operand::Const(constant), dest, node);
            }
            let reader = reader.expect("an unprepared literal has a reader");
            let hir::Type::Function { parameter, .. } =
                &tables.nodes[reader].ty
            else {
                unreachable!("a reader takes the form")
            };
            let hir::Type::Meaning { index: meaning, .. } = &**parameter else {
                unreachable!("the form is a record")
            };
            let record = form_record(form, *meaning, tables);
            let constant = self.lowering.constant(record)?;
            let ty = self.lowering.copied_type(&tables.nodes[node].ty)?;
            let dest = dest.map_or_else(|| self.local(ty, None), Ok)?;
            let target = self.callee(reader)?;
            assert!(
                !matches!(target, Target::Construct { .. } | Target::Value(..)),
                "a literal reader is a member or a declaration"
            );
            let arguments = Arguments {
                args: alloc::vec![Operand::Const(constant)],
                receiver: None,
                argument: Some(self.lowering.copied_forest(parameter)?),
            };
            self.apply(target, arguments, dest, node)?
        })
    }

    pub(super) fn literal_form(
        &self,
        form: &hir::Form,
        constructing: bool,
    ) -> super::Lowered<()> {
        if self.lowering.admission_meter.is_none() {
            return Ok(());
        }
        let mut nodes = if constructing { 8_usize } else { 1 };
        let mut edges = if constructing { 8_usize } else { 0 };
        let mut work = 8_u64;
        let mut magnitude = |n: &Magnitude| -> super::Lowered<()> {
            let limbs = u64::try_from(n.bit_length().div_ceil(64))
                .map_err(|_| crate::meter::RunBound::Work)?;
            let chunks = u64::try_from(n.bit_length().div_ceil(63))
                .map_err(|_| crate::meter::RunBound::Work)?;
            if !constructing {
                work = work
                    .checked_add(limbs)
                    .ok_or(crate::meter::RunBound::Work)?;
                return Ok(());
            }
            // Covers cloned limbs, decimal division scratch/chunks and spelling.
            let conversion = limbs
                .checked_add(1)
                .and_then(|a| {
                    chunks.checked_add(1).and_then(|b| a.checked_mul(b))
                })
                .and_then(|n| n.checked_add(limbs))
                .and_then(|n| n.checked_add(chunks.checked_mul(64)?))
                .ok_or(crate::meter::RunBound::Work)?;
            work = work
                .checked_add(conversion)
                .ok_or(crate::meter::RunBound::Work)?;
            edges = edges
                .checked_add(
                    usize::try_from(
                        limbs
                            .checked_add(chunks)
                            .ok_or(crate::meter::RunBound::Edges)?,
                    )
                    .map_err(|_| crate::meter::RunBound::Edges)?,
                )
                .ok_or(crate::meter::RunBound::Edges)?;
            Ok(())
        };
        match form {
            hir::Form::Whole { magnitude: n, .. } => magnitude(n)?,
            hir::Form::Fraction {
                digits, exponent, ..
            } => {
                magnitude(digits)?;
                magnitude(exponent)?;
            }
            hir::Form::Text(text) => {
                work = work
                    .checked_add(
                        u64::try_from(text.len())
                            .map_err(|_| crate::meter::RunBound::Work)?,
                    )
                    .ok_or(crate::meter::RunBound::Work)?;
            }
            hir::Form::Bytes(bytes) => {
                if constructing {
                    nodes = nodes
                        .checked_add(bytes.len())
                        .ok_or(crate::meter::RunBound::Nodes)?;
                    edges = edges
                        .checked_add(bytes.len())
                        .ok_or(crate::meter::RunBound::Edges)?;
                }
                work = work
                    .checked_add(
                        u64::try_from(bytes.len())
                            .map_err(|_| crate::meter::RunBound::Work)?,
                    )
                    .ok_or(crate::meter::RunBound::Work)?;
            }
            hir::Form::Unit => {}
        }
        self.lowering.charge(nodes, edges, work)
    }

    /// The value a reader prepares now.
    fn prepared(&self, reader: usize, form: &hir::Form) -> Option<Value> {
        prepared(self.tables(), self.lowering.prelude, reader, form)
    }
}

/// Whether a literal node runs its reader, a program's or a prelude
/// reader whose value is not finite, rather than being a constant now.
#[doc(hidden)]
pub fn runs_reader(tables: &hir::Tables, node: usize) -> bool {
    let hir::Kind::Literal {
        form,
        reader: Some(reader),
    } = &tables.nodes[node].kind
    else {
        return false;
    };
    let prelude = tables.prelude_namespace;
    prepared(tables, prelude, *reader, form).is_none()
}

/// Whether a literal node's reader is a host's declaration, an effect
/// that runs when the literal does.
#[doc(hidden)]
pub fn host_reader(tables: &hir::Tables, node: usize) -> bool {
    let hir::Kind::Literal {
        reader: Some(reader),
        ..
    } = &tables.nodes[node].kind
    else {
        return false;
    };
    prelude_declaration(tables, *reader).is_some()
        && !prelude_operation(tables, *reader)
}

/// Whether an operation node names a declaration of the prelude, by name
/// or selected by a concrete meaning: native code, never the host's.
#[doc(hidden)]
pub fn prelude_operation(tables: &hir::Tables, node: usize) -> bool {
    let prelude = tables.prelude_namespace;
    prelude_declaration(tables, node).is_some_and(|index| {
        Some(tables.declarations[index].namespace) == prelude
    })
}

/// The declaration an operation node names, by name or by the row a
/// concrete meaning selects.
fn prelude_declaration(tables: &hir::Tables, node: usize) -> Option<usize> {
    match &tables.nodes[node].kind {
        hir::Kind::Declared(index) => Some(*index),
        hir::Kind::Dispatch {
            receiver: hir::Receiver::Meaning(ty),
            member,
        } => {
            let ty = dispatch::fixed(tables, ty);
            if !dispatch::concrete(&ty) {
                return None;
            }
            let hir::Type::Function { parameter, .. } = &tables.nodes[node].ty
            else {
                return None;
            };
            let selected =
                dispatch::select(tables, *member, &ty, Some(parameter))?;
            match tables.dispatch[*member].rows[selected.row].target {
                hir::Implementation::Declared(index) => Some(index),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The value a reader prepares now: the prelude's reader, named or
/// selected by a concrete meaning.
fn prepared(
    tables: &hir::Tables,
    prelude_namespace: Option<usize>,
    reader: usize,
    form: &hir::Form,
) -> Option<Value> {
    let declaration = prelude_declaration(tables, reader)?;
    if Some(tables.declarations[declaration].namespace) != prelude_namespace {
        return None;
    }
    let label = result_label(&tables.declarations[declaration].ty, tables);
    prelude(form, label)
}

/// The label of a declaration's result meaning, when it is the prelude's.
fn result_label<'a>(ty: &hir::Type, tables: &'a hir::Tables) -> &'a str {
    let mut ty = ty;
    while let hir::Type::Function { result, .. } = ty {
        ty = result;
    }
    match ty {
        hir::Type::Meaning { index, .. } => &tables.meanings[*index].label,
        hir::Type::Unit => "()",
        other => unreachable!("a prelude reader's result {other:?}"),
    }
}

/// A literal with no reader: a word, a path, the unit.
fn plain(form: &hir::Form) -> Value {
    match form {
        hir::Form::Unit => Value::Unit,
        hir::Form::Text(text) => Value::Text(Rc::new(text.clone())),
        other => unreachable!("a {other:?} literal has a reader"),
    }
}

/// A prelude reader's value, by the meaning it reads to; `None` when
/// the nearest float is not finite, so the reader runs and Faults
/// (`08-evaluation.md` §Arithmetic) until the compile phase reports
/// it.
fn prelude(form: &hir::Form, label: &str) -> Option<Value> {
    Some(match (label, form) {
        (
            "Integer",
            hir::Form::Whole {
                negative,
                magnitude,
                ..
            },
        ) => integer(*negative, magnitude),
        ("F64", hir::Form::Whole { .. } | hir::Form::Fraction { .. }) => {
            let value: f64 = decimal(form).parse().expect("a decimal spelling");
            Value::F64(value.is_finite().then_some(value)?)
        }
        ("F32", hir::Form::Whole { .. } | hir::Form::Fraction { .. }) => {
            let value: f32 = decimal(form).parse().expect("a decimal spelling");
            Value::F32(value.is_finite().then_some(value)?)
        }
        ("String", hir::Form::Text(text)) => Value::Text(Rc::new(text.clone())),
        (_, hir::Form::Bytes(bytes)) => Value::bytes(bytes),
        (_, hir::Form::Unit) => Value::Unit,
        (label, form) => unreachable!("the prelude reads {form:?} as {label}"),
    })
}

/// An integer that fits is `Int`; any other is `Big`.
fn integer(negative: bool, magnitude: &Magnitude) -> Value {
    if let Some(small) = magnitude.to_u64() {
        if let Ok(value) = i64::try_from(small) {
            return Value::Int(if negative { -value } else { value });
        }
        if negative && small == 1 << 63 {
            return Value::Int(i64::MIN);
        }
    }
    Value::Big(Rc::new(BigInt {
        negative,
        magnitude: magnitude.clone(),
    }))
}

/// The decimal spelling `core` parses with correct rounding.
fn decimal(form: &hir::Form) -> String {
    match form {
        hir::Form::Whole {
            negative,
            magnitude,
            ..
        } => format!("{}{magnitude}", if *negative { "-" } else { "" }),
        hir::Form::Fraction {
            negative,
            digits,
            exponent_negative,
            exponent,
        } => format!(
            "{}{digits}e{}{exponent}",
            if *negative { "-" } else { "" },
            if *exponent_negative { "-" } else { "" }
        ),
        other => unreachable!("a number spelling of {other:?}"),
    }
}

/// The written form as the prelude's `Form` record, for a program's or a
/// generic body's reader. Affixes are empty until L1.
fn form_record(
    form: &hir::Form,
    meaning: usize,
    tables: &hir::Tables,
) -> Value {
    let constructor = |label: &str| {
        tables.meanings[meaning]
            .constructors
            .iter()
            .position(|constructor| constructor.label == label)
            .expect("Form's constructors")
    };
    let text = |text: &str| Value::Text(Rc::new(String::from(text)));
    let (constructor, fields) = match form {
        hir::Form::Whole {
            negative,
            magnitude,
            radix,
            digits,
        } => (
            constructor("Whole"),
            alloc::vec![
                integer(*negative, magnitude),
                Value::Int(i64::from(*radix)),
                Value::Int(i64::try_from(*digits).expect("digit count fits")),
                text(""),
                text(""),
            ],
        ),
        hir::Form::Fraction {
            negative,
            digits,
            exponent_negative,
            exponent,
        } => (
            constructor("Fraction"),
            alloc::vec![
                integer(*negative, digits),
                integer(*exponent_negative, exponent),
                text(""),
                text(""),
            ],
        ),
        hir::Form::Text(value) => (
            constructor("Text"),
            alloc::vec![text(value), text(""), text("")],
        ),
        hir::Form::Bytes(bytes) => (
            constructor("Bytes"),
            alloc::vec![Value::bytes(bytes), text(""), text("")],
        ),
        hir::Form::Unit => unreachable!("the unit has no reader"),
    };
    Value::Record(Rc::new(Record {
        meaning,
        constructor,
        fields,
    }))
}
