//! The `.fipei` bytes of a model, charged against the ceilings a reader
//! will apply before the output grows.
use super::model::Model;
use alloc::vec::Vec;
use core::mem::size_of;
use fipe_base::{
    artifact::{ArtifactLimits, Export, Member, Source, WriteError},
    codec::sha256::Sha256,
};

const HEADER: usize = 32;
const TAIL: usize = 32;

/// Output bytes that may not pass `limit`.
struct Sink {
    out: Vec<u8>,
    limit: usize,
}

impl Sink {
    fn put(&mut self, bytes: &[u8]) -> Result<(), WriteError> {
        let total = self
            .out
            .len()
            .checked_add(bytes.len())
            .filter(|&total| total <= self.limit)
            .ok_or(WriteError::Limit)?;
        self.out.reserve_exact(total - self.out.len());
        self.out.extend_from_slice(bytes);
        Ok(())
    }
    fn u32(&mut self, value: usize) -> Result<(), WriteError> {
        let value = u32::try_from(value).map_err(|_| WriteError::Limit)?;
        self.put(&value.to_le_bytes())
    }
    fn text(&mut self, text: &str) -> Result<(), WriteError> {
        self.u32(text.len())?;
        self.put(text.as_bytes())
    }
}

/// Checks every count and size the reader bounds, without writing.
fn charge(
    package: &str,
    model: &Model,
    limits: ArtifactLimits,
) -> Result<(), WriteError> {
    let over = |size: usize, limit: usize| {
        if size > limit {
            Err(WriteError::Limit)
        } else {
            Ok(())
        }
    };
    over(package.len(), limits.name)?;
    over(model.sources.len(), limits.sources)?;
    over(model.members.len(), limits.members)?;
    over(model.exports.len(), limits.exports)?;
    let mut declarations = 0_usize;
    for source in &model.sources {
        over(source.name.len(), limits.name)?;
        over(source.declarations.len(), limits.declaration)?;
        declarations = declarations
            .checked_add(source.declarations.len())
            .ok_or(WriteError::Limit)?;
    }
    over(declarations, limits.declarations)?;
    let mut dependencies = 0_usize;
    for member in &model.members {
        over(member.name.len(), limits.name)?;
        dependencies = dependencies
            .checked_add(member.dependencies.len())
            .ok_or(WriteError::Limit)?;
    }
    over(dependencies, limits.dependencies)?;
    for export in &model.exports {
        over(export.path.len(), limits.name)?;
    }
    let tables = model
        .sources
        .len()
        .checked_mul(size_of::<Source<'_>>())
        .and_then(|bytes| {
            bytes.checked_add(
                model.members.len().checked_mul(size_of::<Member<'_>>())?,
            )
        })
        .and_then(|bytes| {
            bytes.checked_add(
                model.exports.len().checked_mul(size_of::<Export<'_>>())?,
            )
        })
        .and_then(|bytes| bytes.checked_add(dependencies.checked_mul(4)?))
        .ok_or(WriteError::Limit)?;
    over(tables, limits.allocations)
}

/// The bytes of `model` for `package`, which a reader with `limits`
/// accepts.
pub(super) fn encode(
    package: &str,
    model: &Model,
    limits: ArtifactLimits,
) -> Result<Vec<u8>, WriteError> {
    charge(package, model, limits)?;
    let mut sink = Sink {
        out: Vec::new(),
        limit: limits.bytes.checked_sub(TAIL).ok_or(WriteError::Limit)?,
    };
    sink.put(b"FIPEI\0\r\n")?;
    sink.put(&[1, 0, 0, 0, 0, 0, 0, 0])?;
    sink.put(&[0; 8])?;
    sink.put(&[1, 0, 0, 0, 0, 0, 0, 0])?;
    debug_assert_eq!(sink.out.len(), HEADER);
    sink.text(package)?;
    sink.put(&model.revision.to_le_bytes())?;
    sink.u32(model.sources.len())?;
    for source in &model.sources {
        let mut record = Sink {
            out: Vec::new(),
            limit: sink.limit - sink.out.len(),
        };
        record.put(&[source.origin])?;
        record.text(&source.name)?;
        record.put(&source.revision.to_le_bytes())?;
        record.put(&source.digest)?;
        record.text(&source.declarations)?;
        frame(&mut sink, &record.out)?;
    }
    sink.u32(model.members.len())?;
    for member in &model.members {
        let mut record = Sink {
            out: Vec::new(),
            limit: sink.limit - sink.out.len(),
        };
        record.put(&member.source.to_le_bytes())?;
        record.put(&[member.kind])?;
        record.text(&member.name)?;
        for span in member.spans {
            record.put(&span.to_le_bytes())?;
        }
        record.u32(member.dependencies.len())?;
        for dependency in &member.dependencies {
            record.put(&dependency.to_le_bytes())?;
        }
        frame(&mut sink, &record.out)?;
    }
    sink.u32(model.exports.len())?;
    for export in &model.exports {
        let mut record = Sink {
            out: Vec::new(),
            limit: sink.limit - sink.out.len(),
        };
        record.text(&export.path)?;
        record.put(&export.member.to_le_bytes())?;
        frame(&mut sink, &record.out)?;
    }
    seal(sink, limits)
}

fn frame(sink: &mut Sink, record: &[u8]) -> Result<(), WriteError> {
    sink.u32(record.len())?;
    sink.put(record)
}

/// Writes the total into the header and the digest of everything before
/// it as the tail.
fn seal(mut sink: Sink, limits: ArtifactLimits) -> Result<Vec<u8>, WriteError> {
    let total = sink
        .out
        .len()
        .checked_add(TAIL)
        .filter(|&total| total <= limits.bytes)
        .ok_or(WriteError::Limit)?;
    let total = u64::try_from(total).map_err(|_| WriteError::Limit)?;
    sink.out[16..24].copy_from_slice(&total.to_le_bytes());
    let mut digest = Sha256::new();
    digest.update(&sink.out);
    sink.limit = limits.bytes;
    sink.put(&digest.finish())?;
    Ok(sink.out)
}

#[cfg(test)]
#[path = "encode_tests.rs"]
mod tests;
