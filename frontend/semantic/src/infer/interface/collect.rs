//! The members an interface records: each export's member and everything
//! its contract refers to, until no new member appears.
use super::{
    members::{describe, locate, Described, Local},
    sources::Sources,
};
use crate::{
    infer::declarations::{Reach, Reached, Subject},
    meter::declarations::Error,
    resolve::Origin,
    token::Span,
    types::TypeName,
};
use alloc::{collections::BTreeMap, vec::Vec};

/// One recorded member and the members its contract refers to, as
/// positions in [`Collected::records`].
pub(super) struct Record {
    pub origin: Origin,
    pub local: Local,
    pub described: Described,
    /// A private member another contract refers to: it is recorded by name
    /// and span alone, with no declaration text.
    pub undisclosed: bool,
    pub dependencies: Vec<usize>,
}

/// Why a member could not be recorded.
pub(super) enum Refused {
    /// The export at this position names a member that is not public.
    Export(usize),
    Interface(Error),
}
impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        Self::Interface(error)
    }
}

pub(super) struct Collected {
    pub records: Vec<Record>,
    /// The position of each export's member, in the order the exports were
    /// given.
    pub exports: Vec<usize>,
}

struct Collector<'a, 'r> {
    sources: &'a Sources<'a>,
    reach: &'a mut Reach<'r>,
    records: Vec<Record>,
    index: BTreeMap<(Origin, Local), usize>,
    queue: Vec<usize>,
}

/// Records `exports` (an origin and a member each) and their closure.
pub(super) fn collect(
    sources: &Sources<'_>,
    reach: &mut Reach<'_>,
    exports: &[(Origin, Local)],
) -> Result<Collected, Refused> {
    let mut collector = Collector {
        sources,
        reach,
        records: Vec::new(),
        index: BTreeMap::new(),
        queue: Vec::new(),
    };
    let mut positions = Vec::new();
    for (at, (origin, local)) in exports.iter().enumerate() {
        let position = collector
            .intern(origin, local)
            .filter(|&position| !collector.records[position].undisclosed)
            .ok_or(Refused::Export(at))?;
        positions.push(position);
    }
    while let Some(position) = collector.queue.pop() {
        let dependencies = collector.depend(position)?;
        collector.records[position].dependencies = dependencies;
    }
    Ok(Collected {
        records: collector.records,
        exports: positions,
    })
}

impl Collector<'_, '_> {
    /// The position of a member, recorded now if it is new. `None` when
    /// the source does not declare it.
    fn intern(&mut self, origin: &Origin, local: &Local) -> Option<usize> {
        let key = (origin.clone(), local.clone());
        if let Some(&position) = self.index.get(&key) {
            return Some(position);
        }
        let described = describe(self.sources.get(origin)?, local)?;
        let undisclosed = !described.public;
        let position = self.records.len();
        self.records.push(Record {
            origin: key.0.clone(),
            local: key.1.clone(),
            described,
            undisclosed,
            dependencies: Vec::new(),
        });
        self.index.insert(key, position);
        if !undisclosed {
            self.queue.push(position);
        }
        Some(position)
    }

    /// Records what the contract of the member at `position` refers to and
    /// returns their positions, increasing and without the member itself.
    fn depend(&mut self, position: usize) -> Result<Vec<usize>, Refused> {
        let (origin, local, site, inferred) = {
            let record = &self.records[position];
            (
                record.origin.clone(),
                record.local.clone(),
                record.described.site,
                record.described.inferred,
            )
        };
        let reached = match (&local, site) {
            (Local::Value(_) | Local::Method { .. }, Some(site))
                if inferred =>
            {
                self.reach.reached(Subject::Inferred {
                    origin: &origin,
                    site,
                })?
            }
            (Local::Value(_) | Local::Method { .. }, Some(site)) => {
                self.reach.reached(Subject::Member {
                    origin: &origin,
                    site,
                })?
            }
            (Local::Type(name), _) => {
                self.reach.reached(Subject::Type(&TypeName {
                    origin,
                    name: name.clone(),
                }))?
            }
            (Local::Constructor { ty, .. }, _) => Reached {
                sites: Vec::new(),
                types: alloc::vec![TypeName {
                    origin,
                    name: ty.clone(),
                }],
            },
            (Local::Value(_) | Local::Method { .. }, None) => {
                Reached::default()
            }
        };
        let mut found = Vec::new();
        for (origin, site) in &reached.sites {
            found.push(self.at_site(origin, *site)?);
        }
        for name in &reached.types {
            found.extend(
                self.intern(&name.origin, &Local::Type(name.name.clone())),
            );
        }
        found.retain(|&other| other != position);
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// The member of `origin` whose name sits at `site`; a contract that
    /// cites a place no member declares is not a valid contract.
    fn at_site(
        &mut self,
        origin: &Origin,
        site: Span,
    ) -> Result<usize, Refused> {
        let invalid = || Error::InvalidContract { module: 0, site };
        let source = self.sources.get(origin).ok_or_else(invalid)?;
        let local = locate(source, site).ok_or_else(invalid)?;
        Ok(self.intern(origin, &local).ok_or_else(invalid)?)
    }
}
