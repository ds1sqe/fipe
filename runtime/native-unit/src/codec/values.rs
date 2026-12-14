//! Encoding and decoding value graphs with a shared memo per message.
use super::types::{type_into, TypeForest};
use super::{bytes, number, Error, Reader};
use fipe_base::token::Magnitude;
use fipe_value::value::{self, float::Float, Packed, Record, Value};
use std::{collections::BTreeMap, rc::Rc};

/// The value a function in a main line or a result decodes to: a
/// closure of no body, which only shows, as `<function>`.
#[must_use]
pub fn function() -> Value {
    Value::Function(Rc::new(value::Closure {
        body: usize::MAX,
        captures: Vec::new(),
        meanings: Vec::new(),
        filled: Vec::new(),
        guards: Vec::new(),
    }))
}

// Value containers are bounded independently of their descriptive Type roots.
pub(super) const MAX_VALUE_DEPTH: usize = 256;
pub(super) const VALUE_REFERENCE: u64 = 12;
type Allocation = (u8, usize);

#[derive(Clone, Copy)]
struct ValueProperties {
    height: usize,
    opaque_safe: bool,
}
impl ValueProperties {
    fn allowed(self, depth: usize, shown: bool) -> Result<(), Error> {
        if depth
            .checked_add(self.height)
            .is_none_or(|n| n > MAX_VALUE_DEPTH)
        {
            return Err(Error::Malformed);
        }
        if !shown && !self.opaque_safe {
            return Err(Error::Opaque);
        }
        Ok(())
    }
}
fn container_properties(
    parts: impl IntoIterator<Item = ValueProperties>,
) -> Result<ValueProperties, Error> {
    let mut height = 0;
    let mut opaque_safe = true;
    for part in parts {
        height = height.max(part.height);
        opaque_safe &= part.opaque_safe;
    }
    height += 1;
    if height > MAX_VALUE_DEPTH {
        return Err(Error::Malformed);
    }
    Ok(ValueProperties {
        height,
        opaque_safe,
    })
}
pub(super) fn value_allocation(value: &Value) -> Option<Allocation> {
    match value {
        Value::Seq(p) => Some((0, Rc::as_ptr(p) as usize)),
        Value::Tuple(p) => Some((1, Rc::as_ptr(p) as usize)),
        Value::Record(p) => Some((2, Rc::as_ptr(p) as usize)),
        Value::Packed(p) => Some((3, Rc::as_ptr(p) as usize)),
        _ => None,
    }
}
enum WrittenValue {
    Visiting,
    Complete {
        index: usize,
        properties: ValueProperties,
    },
}
pub(super) struct ValueWriter<'a> {
    pub(super) out: &'a mut Vec<u8>,
    memo: BTreeMap<Allocation, WrittenValue>,
    completed: usize,
}
impl<'a> ValueWriter<'a> {
    pub(super) const fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            memo: BTreeMap::new(),
            completed: 0,
        }
    }
    pub(super) fn values(
        &mut self,
        values: &[Value],
        shown: bool,
    ) -> Result<(), Error> {
        number(self.out, values.len() as u64);
        for value in values {
            self.value(value, shown)?;
        }
        Ok(())
    }
    pub(super) fn keyed(
        &mut self,
        values: &[(usize, Value)],
        shown: bool,
    ) -> Result<(), Error> {
        number(self.out, values.len() as u64);
        for (key, value) in values {
            number(self.out, *key as u64);
            self.value(value, shown)?;
        }
        Ok(())
    }
    fn scalar(
        &mut self,
        value: &Value,
        shown: bool,
    ) -> Result<ValueProperties, Error> {
        let opaque_safe = match value {
            Value::Unit => {
                number(self.out, 0);
                true
            }
            Value::Int(int) => {
                number(self.out, 1);
                self.out.extend(int.to_le_bytes());
                true
            }
            Value::Big(big) => {
                number(self.out, 2);
                number(self.out, u64::from(big.negative));
                bytes(self.out, big.magnitude.to_string().as_bytes());
                true
            }
            Value::F32(float) => {
                Float::F32(*float).finite().map_err(|_| Error::Malformed)?;
                number(self.out, 3);
                number(self.out, u64::from(float.to_bits()));
                true
            }
            Value::F64(float) => {
                Float::F64(*float).finite().map_err(|_| Error::Malformed)?;
                number(self.out, 4);
                number(self.out, float.to_bits());
                true
            }
            Value::Text(text) => {
                number(self.out, 5);
                bytes(self.out, text.as_bytes());
                true
            }
            Value::Function(_) if shown => {
                number(self.out, 10);
                false
            }
            Value::Resource(_) | Value::Function(_) | Value::Meaning(_) => {
                return Err(Error::Opaque)
            }
            _ => unreachable!("noncontainer value"),
        };
        Ok(ValueProperties {
            height: 0,
            opaque_safe,
        })
    }

    fn finish(
        &mut self,
        identity: Allocation,
        count: usize,
        done: &mut Vec<ValueProperties>,
    ) -> Result<(), Error> {
        let start = done.len().checked_sub(count).ok_or(Error::Malformed)?;
        let properties = container_properties(done[start..].iter().copied())?;
        done.truncate(start);
        let index = self.completed;
        self.completed =
            self.completed.checked_add(1).ok_or(Error::Malformed)?;
        self.memo
            .insert(identity, WrittenValue::Complete { index, properties });
        done.push(properties);
        Ok(())
    }

    fn container_header<'v>(&mut self, value: &'v Value) -> &'v [Value] {
        match value {
            Value::Seq(parts) | Value::Tuple(parts) => {
                number(
                    self.out,
                    if matches!(value, Value::Seq(_)) { 6 } else { 7 },
                );
                number(self.out, parts.len() as u64);
                parts
            }
            Value::Record(record) => {
                number(self.out, 8);
                number(self.out, record.meaning as u64);
                number(self.out, record.constructor as u64);
                number(self.out, record.fields.len() as u64);
                &record.fields
            }
            Value::Packed(packed) => {
                number(self.out, 11);
                type_into(self.out, packed.source_type());
                type_into(self.out, packed.target_type());
                std::slice::from_ref(packed.value())
            }
            _ => unreachable!("container identity"),
        }
    }

    pub(super) fn value(
        &mut self,
        value: &Value,
        shown: bool,
    ) -> Result<(), Error> {
        enum Job<'a> {
            Read(&'a Value, usize),
            Finish(Allocation, usize),
        }
        let mut jobs = vec![Job::Read(value, 0)];
        let mut done: Vec<ValueProperties> = Vec::new();
        while let Some(job) = jobs.pop() {
            match job {
                Job::Finish(identity, count) => {
                    self.finish(identity, count, &mut done)?;
                }
                Job::Read(value, depth) => {
                    if depth > MAX_VALUE_DEPTH {
                        return Err(Error::Malformed);
                    }
                    let Some(identity) = value_allocation(value) else {
                        done.push(self.scalar(value, shown)?);
                        continue;
                    };
                    if let Some(known) = self.memo.get(&identity) {
                        let WrittenValue::Complete { index, properties } =
                            known
                        else {
                            return Err(Error::Malformed);
                        };
                        properties.allowed(depth, shown)?;
                        number(self.out, VALUE_REFERENCE);
                        number(self.out, *index as u64);
                        done.push(*properties);
                        continue;
                    }
                    if depth == MAX_VALUE_DEPTH {
                        return Err(Error::Malformed);
                    }
                    self.memo.insert(identity, WrittenValue::Visiting);
                    let children = self.container_header(value);
                    jobs.push(Job::Finish(identity, children.len()));
                    jobs.extend(
                        children
                            .iter()
                            .rev()
                            .map(|child| Job::Read(child, depth + 1)),
                    );
                }
            }
        }
        debug_assert_eq!(done.len(), 1);
        Ok(())
    }
}

/// A standalone value starts a fresh message memo.
pub(super) fn value_into(
    out: &mut Vec<u8>,
    value: &Value,
    shown: bool,
) -> Result<(), Error> {
    ValueWriter::new(out).value(value, shown)
}

#[derive(Clone)]
struct ReadValue {
    value: Value,
    properties: ValueProperties,
}
enum ValueShape {
    Seq,
    Tuple,
    Record(usize, usize),
    Packed(TypeForest),
}
pub(super) struct ValueReader<'r, 'a> {
    pub(super) input: &'r mut Reader<'a>,
    memo: Vec<ReadValue>,
}
impl<'r, 'a> ValueReader<'r, 'a> {
    pub(super) const fn new(input: &'r mut Reader<'a>) -> Self {
        Self {
            input,
            memo: Vec::new(),
        }
    }
    fn count(&mut self, minimum: usize) -> Result<usize, Error> {
        let count = self.input.index()?;
        if count > self.input.0.len() / minimum {
            return Err(Error::Short);
        }
        Ok(count)
    }
    pub(super) fn values(&mut self, shown: bool) -> Result<Vec<Value>, Error> {
        let count = self.count(8)?;
        let mut values = Vec::new();
        for _ in 0..count {
            values.push(self.value(shown)?);
        }
        Ok(values)
    }
    pub(super) fn keyed(
        &mut self,
        shown: bool,
    ) -> Result<Vec<(usize, Value)>, Error> {
        let count = self.count(16)?;
        let mut values = Vec::new();
        for _ in 0..count {
            values.push((self.input.index()?, self.value(shown)?));
        }
        Ok(values)
    }
    fn finish(
        &mut self,
        shape: ValueShape,
        count: usize,
        done: &mut Vec<ReadValue>,
    ) -> Result<(), Error> {
        let start = done.len().checked_sub(count).ok_or(Error::Malformed)?;
        let parts = done.split_off(start);
        let properties =
            container_properties(parts.iter().map(|p| p.properties))?;
        let mut values: Vec<_> = parts.into_iter().map(|p| p.value).collect();
        let value = match shape {
            ValueShape::Seq => Value::seq(values),
            ValueShape::Tuple => Value::Tuple(Rc::new(values)),
            ValueShape::Record(meaning, constructor) => {
                Value::Record(Rc::new(Record {
                    meaning,
                    constructor,
                    fields: values,
                }))
            }
            ValueShape::Packed(mut roots) => {
                let target = roots.0.pop().expect("target");
                let source = roots.0.pop().expect("source");
                Value::Packed(Rc::new(
                    Packed::from_data(
                        source,
                        target,
                        &values.pop().expect("payload"),
                    )
                    .ok_or(Error::Opaque)?,
                ))
            }
        };
        let entry = ReadValue { value, properties };
        self.memo.push(entry.clone());
        done.push(entry);
        Ok(())
    }

    fn scalar(&mut self, tag: u64, shown: bool) -> Result<ReadValue, Error> {
        let value = match tag {
            0 => Value::Unit,
            1 => Value::Int(self.input.number()?.cast_signed()),
            2 => {
                let negative = self.input.number()? != 0;
                let magnitude = Magnitude::parse(&self.input.text()?, 10)
                    .ok_or(Error::Malformed)?;
                Value::Big(Rc::new(value::BigInt {
                    negative,
                    magnitude,
                }))
            }
            3 => Float::F32(f32::from_bits(
                u32::try_from(self.input.number()?)
                    .map_err(|_| Error::Malformed)?,
            ))
            .finite()
            .map_err(|_| Error::Malformed)?,
            4 => Float::F64(f64::from_bits(self.input.number()?))
                .finite()
                .map_err(|_| Error::Malformed)?,
            5 => Value::text(&self.input.text()?),
            10 if shown => function(),
            _ => return Err(Error::Tag(tag)),
        };
        Ok(ReadValue {
            value,
            properties: ValueProperties {
                height: 0,
                opaque_safe: tag != 10,
            },
        })
    }

    pub(super) fn value(&mut self, shown: bool) -> Result<Value, Error> {
        enum Job {
            Read(usize),
            Finish(ValueShape, usize),
        }
        let mut jobs = vec![Job::Read(0)];
        let mut reads = 1_usize;
        let mut done: Vec<ReadValue> = Vec::new();
        while let Some(job) = jobs.pop() {
            match job {
                Job::Finish(shape, count) => {
                    self.finish(shape, count, &mut done)?;
                }
                Job::Read(depth) => {
                    reads -= 1;
                    if depth > MAX_VALUE_DEPTH {
                        return Err(Error::Malformed);
                    }
                    let tag = self.input.number()?;
                    if matches!(tag, 6 | 7 | 8 | 11) && depth == MAX_VALUE_DEPTH
                    {
                        return Err(Error::Malformed);
                    }
                    if tag == VALUE_REFERENCE {
                        let index = self.input.index()?;
                        let entry =
                            self.memo.get(index).ok_or(Error::Malformed)?;
                        entry.properties.allowed(depth, shown)?;
                        done.push(entry.clone());
                        continue;
                    }
                    let (shape, count) = match tag {
                        6 | 7 => (
                            if tag == 6 {
                                ValueShape::Seq
                            } else {
                                ValueShape::Tuple
                            },
                            self.count(8)?,
                        ),
                        8 => {
                            let meaning = self.input.index()?;
                            let constructor = self.input.index()?;
                            (
                                ValueShape::Record(meaning, constructor),
                                self.count(8)?,
                            )
                        }
                        11 => {
                            let mut roots =
                                TypeForest(vec![self.input.type_root()?]);
                            roots.0.push(self.input.type_root()?);
                            (ValueShape::Packed(roots), 1)
                        }
                        _ => {
                            done.push(self.scalar(tag, shown)?);
                            continue;
                        }
                    };
                    reads = reads.checked_add(count).ok_or(Error::Malformed)?;
                    if reads > self.input.0.len() / 8 {
                        return Err(Error::Short);
                    }
                    jobs.push(Job::Finish(shape, count));
                    jobs.extend((0..count).map(|_| Job::Read(depth + 1)));
                }
            }
        }
        let result = done.pop().ok_or(Error::Malformed)?;
        debug_assert!(done.is_empty());
        Ok(result.value)
    }
}
