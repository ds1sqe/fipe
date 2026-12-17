//! Borrow scalar arguments and copy scalar replies; no resource/tree conversion.
use crate::{abi, Error};
use fipe_hir::hir::Type;
use fipe_value::value::{Prelude, Value};
use std::mem::{align_of, size_of};

/// Pointer provenance and allocation validity remain the provider's obligation.
pub unsafe fn slice<'a, T>(
    data: *const T,
    len: usize,
) -> Result<&'a [T], Error> {
    if len == 0 {
        return Ok(&[]);
    }
    check_nonempty_buffer(data, len)?;
    Ok(unsafe { std::slice::from_raw_parts(data, len) })
}

// Inspect only the metadata. The caller still supplies the storage.
pub fn check_nonempty_buffer<T>(
    data: *const T,
    len: usize,
) -> Result<(), Error> {
    if data.is_null() {
        return Err(Error::NullBuffer);
    }
    if !(data as usize).is_multiple_of(align_of::<T>()) {
        return Err(Error::BufferAlignment);
    }
    if len > (isize::MAX as usize) / size_of::<T>() {
        return Err(Error::BufferLength);
    }
    Ok(())
}

pub unsafe fn text<'a>(bytes: abi::Bytes) -> Result<&'a str, Error> {
    std::str::from_utf8(unsafe { slice(bytes.data, bytes.len)? }).map_err(
        |error| Error::TextEncoding {
            valid_up_to: error.valid_up_to(),
        },
    )
}

pub fn tag(ty: &Type, prelude: &Prelude) -> Result<u32, Error> {
    match ty {
        Type::Unit => Ok(abi::UNIT),
        Type::Meaning { index, arguments } if arguments.is_empty() => {
            if Some(*index) == prelude.integer {
                Ok(abi::INTEGER)
            } else if Some(*index) == prelude.f64 {
                Ok(abi::FLOAT)
            } else if Some(*index) == prelude.string {
                Ok(abi::TEXT)
            } else {
                Err(Error::DeclarationType)
            }
        }
        Type::Meaning { .. }
        | Type::Parameter(_)
        | Type::Session(_)
        | Type::Number(_)
        | Type::Tuple(_)
        | Type::Array { .. }
        | Type::Function { .. }
        | Type::Packed(_)
        | Type::All(_)
        | Type::Not(_)
        | Type::Sum(_) => Err(Error::DeclarationType),
    }
}

pub fn encode(value: &Value, tag: u32) -> Result<abi::Value, Error> {
    match (value, tag) {
        (Value::Unit, abi::UNIT) => Ok(abi::Value::default()),
        (Value::Int(n), abi::INTEGER) => Ok(abi::Value::integer(*n)),
        (Value::Big(_), abi::INTEGER) => Err(Error::IntegerForm),
        (Value::F64(n), abi::FLOAT) if n.is_finite() => {
            Ok(abi::Value::float(*n))
        }
        (Value::F64(_), abi::FLOAT) => Err(Error::ArgumentFloat),
        (Value::Text(text), abi::TEXT) => Ok(abi::Value::text(text)),
        _ => Err(Error::ArgumentType {
            expected: match tag {
                abi::UNIT => "()",
                abi::INTEGER => "Integer",
                abi::FLOAT => "F64",
                abi::TEXT => "String",
                _ => "a supported scalar",
            },
            actual: match value {
                Value::Unit => "()",
                Value::Int(_) | Value::Big(_) => "Integer",
                Value::F32(_) => "F32",
                Value::F64(_) => "F64",
                Value::Text(_) => "String",
                Value::Resource(_) => "a resource",
                Value::Seq(_) => "a sequence",
                Value::Tuple(_) => "a tuple",
                Value::Record(_) => "a record",
                Value::Function(_) => "a function",
                Value::Meaning(_) => "a type witness",
                Value::Packed(_) => "a packed value",
            },
        }),
    }
}

pub unsafe fn decode(value: &abi::Value) -> Result<Value, Error> {
    match value.tag {
        abi::UNIT => Ok(Value::Unit),
        abi::INTEGER => Ok(Value::Int(value.integer)),
        abi::FLOAT if value.float.is_finite() => Ok(Value::F64(value.float)),
        abi::TEXT => Ok(Value::text(unsafe { text(value.bytes)? })),
        abi::FLOAT => Err(Error::ReplyFloat),
        tag => Err(Error::ReplyTag(tag)),
    }
}
