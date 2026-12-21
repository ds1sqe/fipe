//! The records of one interface before they are framed: sources, members
//! and exports with their spans, in the order the artifact keeps them.
use super::{
    collect::{Collected, Record},
    sources::Sources,
};
use alloc::{string::String, vec::Vec};
use fipe_base::{
    artifact::{InterfaceArtifact, MemberKind, SourceOrigin},
    codec::sha256::Sha256,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SourceRecord {
    pub origin: u8,
    pub name: String,
    pub revision: u64,
    pub digest: [u8; 32],
    pub declarations: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MemberRecord {
    pub source: u32,
    pub kind: u8,
    pub name: String,
    /// Original, declaration, signature and docs, each start then end.
    pub spans: [u32; 8],
    pub dependencies: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExportRecord {
    pub path: String,
    pub member: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Model {
    pub revision: u64,
    pub sources: Vec<SourceRecord>,
    pub members: Vec<MemberRecord>,
    pub exports: Vec<ExportRecord>,
}

/// A source or span past what 32-bit spans can describe.
pub(super) struct TooLong;

impl Model {
    /// The records of `collected` over the sources that hold a recorded
    /// member and every library source, with revisions still unset (0).
    pub(super) fn build(
        sources: &Sources<'_>,
        collected: &Collected,
        paths: &[&str],
    ) -> Result<Self, TooLong> {
        let keep: Vec<usize> = sources
            .all()
            .iter()
            .enumerate()
            .filter(|(_, source)| {
                source.tag == SourceOrigin::File
                    || collected
                        .records
                        .iter()
                        .any(|record| record.origin == source.origin)
            })
            .map(|(at, _)| at)
            .collect();
        let slot = |record: &Record| {
            keep.iter()
                .position(|&at| sources.all()[at].origin == record.origin)
        };
        let mut order: Vec<usize> = (0..collected.records.len()).collect();
        let mut keys = Vec::new();
        for record in &collected.records {
            let range = &record.described.original;
            keys.push((
                slot(record).ok_or(TooLong)?,
                u32::try_from(range.start).map_err(|_| TooLong)?,
                u32::try_from(range.end).map_err(|_| TooLong)?,
            ));
        }
        order.sort_by(|&a, &b| {
            let (x, y) = (&collected.records[a], &collected.records[b]);
            (keys[a], x.described.kind as u8, x.described.name.as_bytes()).cmp(
                &(keys[b], y.described.kind as u8, y.described.name.as_bytes()),
            )
        });
        let mut rank = alloc::vec![0_u32; order.len()];
        for (at, &position) in order.iter().enumerate() {
            rank[position] = u32::try_from(at).map_err(|_| TooLong)?;
        }
        let mut model = Self {
            revision: 0,
            sources: Vec::new(),
            members: Vec::new(),
            exports: Vec::new(),
        };
        for &at in &keep {
            let source = &sources.all()[at];
            u32::try_from(source.text.len()).map_err(|_| TooLong)?;
            let mut digest = Sha256::new();
            digest.update(source.text.as_bytes());
            model.sources.push(SourceRecord {
                origin: source.tag as u8,
                name: String::from(source.name),
                revision: 0,
                digest: digest.finish(),
                declarations: String::new(),
            });
        }
        for &position in &order {
            let record = &collected.records[position];
            let mut member = member_of(record, &keys[position]);
            member.source =
                u32::try_from(keys[position].0).map_err(|_| TooLong)?;
            let source = &mut model.sources[keys[position].0];
            write_text(source, record, &mut member)?;
            member.dependencies = record
                .dependencies
                .iter()
                .map(|&other| rank[other])
                .collect();
            member.dependencies.sort_unstable();
            model.members.push(member);
        }
        for (path, &position) in paths.iter().zip(&collected.exports) {
            model.exports.push(ExportRecord {
                path: String::from(*path),
                member: rank[position],
            });
        }
        model
            .exports
            .sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        Ok(model)
    }

    /// The records of a parsed artifact.
    pub(super) fn of(view: &InterfaceArtifact<'_>) -> Self {
        Self {
            revision: view.revision(),
            sources: view
                .sources()
                .iter()
                .map(|source| SourceRecord {
                    origin: source.origin as u8,
                    name: String::from(source.name),
                    revision: source.revision,
                    digest: source.digest,
                    declarations: String::from(source.declarations),
                })
                .collect(),
            members: view
                .members()
                .iter()
                .map(|member| MemberRecord {
                    source: member.source,
                    kind: member.kind as u8,
                    name: String::from(member.name),
                    spans: [
                        member.original.start,
                        member.original.end,
                        member.declaration.start,
                        member.declaration.end,
                        member.signature.start,
                        member.signature.end,
                        member.docs.start,
                        member.docs.end,
                    ],
                    dependencies: member.dependencies.clone(),
                })
                .collect(),
            exports: view
                .exports()
                .iter()
                .map(|export| ExportRecord {
                    path: String::from(export.path),
                    member: export.member,
                })
                .collect(),
        }
    }

    /// Whether the records are the same apart from every revision.
    pub(super) fn same_content(&self, other: &Self) -> bool {
        let bare = |model: &Self| {
            let mut model = model.clone();
            model.revision = 0;
            model
                .sources
                .iter_mut()
                .for_each(|source| source.revision = 0);
            model
        };
        bare(self) == bare(other)
    }
}

fn member_of(record: &Record, key: &(usize, u32, u32)) -> MemberRecord {
    let kind = if record.undisclosed {
        MemberKind::ContractDependency
    } else {
        record.described.kind
    };
    MemberRecord {
        source: 0,
        kind: kind as u8,
        name: record.described.name.clone(),
        spans: [key.1, key.2, 0, 0, 0, 0, 0, 0],
        dependencies: Vec::new(),
    }
}

/// Appends the member's documentation and declaration to its source's
/// text and sets the spans that index it.
fn write_text(
    source: &mut SourceRecord,
    record: &Record,
    member: &mut MemberRecord,
) -> Result<(), TooLong> {
    if record.undisclosed {
        return Ok(());
    }
    let text = &mut source.declarations;
    let described = &record.described;
    if !described.docs.is_empty() {
        let start = u32::try_from(text.len()).map_err(|_| TooLong)?;
        text.push_str(&described.docs);
        let end = u32::try_from(text.len()).map_err(|_| TooLong)?;
        text.push('\n');
        member.spans[6] = start;
        member.spans[7] = end;
    }
    let start = text.len();
    text.push_str(&described.declaration);
    let at = |offset: usize| u32::try_from(start + offset).map_err(|_| TooLong);
    member.spans[2] = at(0)?;
    member.spans[3] = at(described.declaration.len())?;
    member.spans[4] = at(described.signature.start)?;
    member.spans[5] = at(described.signature.end)?;
    text.push('\n');
    u32::try_from(text.len()).map_err(|_| TooLong)?;
    Ok(())
}
