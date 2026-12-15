//! Prepared data operations and field leases.
use super::metadata::SchemaObservation;
use super::registry::FieldEntry;
use super::{
    next, Access, DataError, FieldId, Need, RecordState, Result, SharedRecord,
};
use fipe_value::value::Value;
use std::{rc::Rc, sync::Arc};

#[cfg_attr(not(feature = "runner"), expect(dead_code))]
pub(super) fn integer(value: &Value) -> Result<i64> {
    match value {
        Value::Int(n) => Ok(*n),
        Value::Big(b) => {
            match Value::integer(b.negative, b.magnitude.clone()) {
                Value::Int(n) => Ok(n),
                _ => Err(DataError::Overflow),
            }
        }
        _ => Err(DataError::Type),
    }
}
fn schema_check(
    a: &Access,
    s: &RecordState,
    o: &SchemaObservation,
) -> Result<()> {
    if !Arc::ptr_eq(&a.provider.0.identity, &o.provider)
        || s.source != o.source_revision()
        || s.schema != o.schema_revision()
    {
        Err(DataError::Stale)
    } else {
        Ok(())
    }
}
#[derive(Clone, Copy)]
pub enum Row {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Get,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Set,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Load,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Store,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Add,
}
pub enum Operation {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Value(Value),
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Field(Rc<FieldEntry>, Option<Value>),
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Row(Access, Row, Option<Value>),
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    SchemaRead(Access, SchemaObservation, String),
    Observe(Access, SchemaObservation),
}
impl Operation {
    pub(crate) fn observe(self) -> Result<SchemaObservation> {
        let Self::Observe(a, o) = self else {
            return Err(DataError::Type);
        };
        {
            let s = a.provider.lock()?;
            a.check(&s, Need::SCHEMA)?;
            schema_check(&a, &s, &o)?;
        }
        Ok(o)
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(crate) fn run(self) -> Result<Value> {
        match self {
            Self::Value(v) => Ok(v),
            Self::Observe(_, _) => Err(DataError::Profile),
            Self::Field(entry, value) => {
                let lease = entry.lease(value.as_ref())?;
                #[cfg(test)]
                lease.gate();
                if let Some(value) = value {
                    lease.write(integer(&value)?)?;
                    Ok(Value::Unit)
                } else {
                    Ok(Value::Int(lease.read()?))
                }
            }
            Self::SchemaRead(a, o, name) => {
                let mut s = a.provider.lock()?;
                a.check(
                    &s,
                    Need {
                        schema: true,
                        ..Need::row(true, false, false)
                    },
                )?;
                schema_check(&a, &s, &o)?;
                s.idle()?;
                let field = FieldId::named(&name)?;
                let reads = next(s.reads)?;
                let n = s.read(s.offset(field));
                s.reads = reads;
                Ok(Value::Int(n))
            }
            Self::Row(a, op, value) => {
                let read = matches!(op, Row::Get | Row::Load | Row::Add);
                let write = matches!(op, Row::Set | Row::Store | Row::Add);
                let atomic = matches!(op, Row::Load | Row::Store | Row::Add);
                let mut s = a.provider.lock()?;
                a.check(&s, Need::row(read, write, atomic))?;
                s.idle()?;
                let numeric = value.as_ref().map(integer).transpose()?;
                let reads = if read { next(s.reads)? } else { s.reads };
                let writes = if write { next(s.writes)? } else { s.writes };
                let adds = if matches!(op, Row::Add) {
                    next(s.adds)?
                } else {
                    s.adds
                };
                let data = if write { next(s.data)? } else { s.data };
                let offset = s.offset(FieldId::Counter);
                let old = if read { s.read(offset) } else { 0 };
                let n = if matches!(op, Row::Add) {
                    old.checked_add(numeric.ok_or(DataError::Type)?)
                        .ok_or(DataError::Overflow)?
                } else {
                    numeric.unwrap_or(old)
                };
                if write {
                    s.write(offset, n);
                }
                s.reads = reads;
                s.writes = writes;
                s.adds = adds;
                s.data = data;
                if read {
                    Ok(Value::Int(old))
                } else {
                    Ok(Value::Unit)
                }
            }
        }
    }
}
pub(super) struct FieldLease {
    provider: SharedRecord,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    offset: usize,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    write: bool,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    next_revision: Option<u64>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    next_success: u64,
    attempted: bool,
}
impl FieldEntry {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn lease(&self, value: Option<&Value>) -> Result<FieldLease> {
        let write = value.is_some();
        let mut s = self.access.provider.lock()?;
        if (write && !self.write) || (!write && !self.read) {
            return Err(DataError::Denied);
        }
        self.access.check(&s, Need::row(!write, write, false))?;
        if s.source != self.source
            || s.schema != self.schema
            || s.data != self.data
        {
            return Err(DataError::Stale);
        }
        s.idle()?;
        SharedRecord::validate_layout(
            self.layout,
            self.field.offset,
            self.field.width,
        )?;
        if let Some(v) = value {
            integer(v)?;
        }
        let revision = if write { Some(next(s.data)?) } else { None };
        let success = next(if write { s.writes } else { s.reads })?;
        s.leased = true;
        Ok(FieldLease {
            provider: self.access.provider.clone(),
            offset: self.field.offset,
            write,
            next_revision: revision,
            next_success: success,
            attempted: false,
        })
    }
}
impl FieldLease {
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn read(mut self) -> Result<i64> {
        if self.write {
            return Err(DataError::Type);
        }
        let mut s = self.provider.lock()?;
        let n = s.read(self.offset);
        s.reads = self.next_success;
        s.leased = false;
        self.attempted = true;
        Ok(n)
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    fn write(mut self, n: i64) -> Result<()> {
        if !self.write {
            return Err(DataError::Type);
        }
        let mut s = self.provider.lock()?;
        s.write(self.offset, n);
        s.data = self.next_revision.expect("write permit");
        s.writes = self.next_success;
        s.leased = false;
        self.attempted = true;
        Ok(())
    }
}
impl Drop for FieldLease {
    fn drop(&mut self) {
        if !self.attempted {
            let mut s = self
                .provider
                .0
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            s.leased = false;
        }
    }
}

#[cfg(test)]
impl FieldLease {
    fn gate(&self) {
        let gate = self.provider.0.gate.lock().unwrap().clone();
        if let Some(g) = gate {
            g.admitted.send(()).expect("parent admission observer");
            g.release
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(300))
                .expect("parent release/rescue");
        }
    }
}
