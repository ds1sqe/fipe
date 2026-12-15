//! Joining host requirements and remapping body and use indices.
use crate::capture::copy::{source_types, tables};
use crate::capture::{same, Requirements};
use crate::hir::host::{drain_operation, BodyOperation, Row};
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::copy::{tables::drain_row, Copier};
use crate::{hir, typed};
use alloc::{rc::Rc, vec::Vec};

impl Requirements {
    #[doc(hidden)]
    pub fn joined(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
    ) -> Option<Rc<Self>> {
        Self::joined_using(kept, incoming, bodies, size, tables, None)
            .expect("ordinary requirement joining has no proof limit")
    }

    #[doc(hidden)]
    pub fn joined_bounded(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
        meter: Rc<RunMeter>,
    ) -> Result<Option<Rc<Self>>, RunError> {
        Self::joined_using(
            kept,
            incoming,
            bodies,
            size,
            tables,
            Some(&Copier { meter }),
        )
    }

    fn joined_using(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
        copier: Option<&Copier>,
    ) -> Result<Option<Rc<Self>>, RunError> {
        let (Some(kept), Some(incoming)) = (kept, incoming) else {
            return Ok(None);
        };
        let meter = copier.map(|copier| &copier.meter);
        let mut result = match copier {
            Some(copier) => kept.copied(copier)?,
            None => kept.clone(),
        };
        result.retain_rows_using(tables, meter)?;

        result.resize_bodies(size, meter)?;
        let uses = result.uses.len();
        result.append_uses(incoming, copier)?;
        result.join_bodies(incoming, bodies, uses, copier)?;
        result.join_rows(incoming, uses, meter)?;
        result.join_identities(incoming, copier)?;
        result.append_checked(incoming, copier)?;
        result.retain_rows_using(tables, meter)?;
        if let Some(meter) = meter {
            meter.nodes(1)?;
        }
        Ok(Some(Rc::new(result)))
    }

    fn resize_bodies(
        &mut self,
        size: usize,
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<(), RunError> {
        if let Some(meter) = meter {
            if size < self.bodies.len() || size < self.operations.len() {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            let added = size
                .saturating_sub(self.bodies.len())
                .checked_add(size.saturating_sub(self.operations.len()))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.nodes(added)?;
            meter.edges(added)?;
        }
        self.bodies.resize(size, Vec::new());
        self.operations.resize(size, Vec::new());
        Ok(())
    }

    fn append_uses(
        &mut self,
        incoming: &Self,
        copier: Option<&Copier>,
    ) -> Result<(), RunError> {
        let meter = copier.map(|copier| &copier.meter);
        let sources = self.sources.len();
        if let Some(meter) = meter {
            meter.edges(incoming.sources.len())?;
        }
        self.sources.extend(incoming.sources.iter().cloned());
        if let Some(meter) = meter {
            meter.edges(incoming.uses.len())?;
        }
        for usage in &incoming.uses {
            let mut usage = match copier {
                Some(copier) => tables::usage(
                    copier,
                    usage,
                    incoming.sources.get(usage.source).ok_or_else(|| {
                        RunError::InvalidReference {
                            at: Locator::default(),
                        }
                    })?,
                )?,
                None => usage.clone(),
            };
            usage.source = shifted(usage.source, sources, meter)?;
            self.uses.push(usage);
        }
        Ok(())
    }

    fn join_bodies(
        &mut self,
        incoming: &Self,
        bodies: &[Option<usize>],
        uses: usize,
        copier: Option<&Copier>,
    ) -> Result<(), RunError> {
        let meter = copier.map(|copier| &copier.meter);
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(bodies.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for (own, target) in bodies.iter().enumerate() {
            let Some(target) = target else { continue };
            let Some(references) = incoming.bodies.get(own) else {
                continue;
            };
            if copier.is_some()
                && (*target >= self.bodies.len()
                    || own >= incoming.operations.len())
            {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            if let Some(meter) = meter {
                meter.edges(references.len())?;
                meter.edges(incoming.operations[own].len())?;
                for operation in &self.operations[*target] {
                    same(
                        &operation.operation,
                        &operation.operation,
                        Some(meter),
                    )?;
                }
                meter.work(
                    u64::try_from(self.bodies[*target].len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                for operation in &mut self.operations[*target] {
                    drain_operation(&mut operation.operation);
                }
            }
            self.bodies[*target].clear();
            for index in references {
                self.bodies[*target].push(shifted(*index, uses, meter)?);
            }
            self.operations[*target].clear();
            for operation in &incoming.operations[own] {
                let mut operation = match copier {
                    Some(copier) => {
                        copier.meter.nodes(1)?;
                        BodyOperation {
                            usage: operation.usage,
                            operation: copier
                                .operation(&operation.operation)?,
                        }
                    }
                    None => operation.clone(),
                };
                operation.usage = shifted(operation.usage, uses, meter)?;
                self.operations[*target].push(operation);
            }
        }
        Ok(())
    }

    fn join_rows(
        &mut self,
        incoming: &Self,
        uses: usize,
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<(), RunError> {
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(incoming.rows.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for row in &incoming.rows {
            if let Some(meter) = meter {
                meter.work(
                    u64::try_from(self.rows.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                meter.nodes(1)?;
                meter.edges(1)?;
            }
            self.rows.retain(|old| {
                old.dispatch != row.dispatch || old.row != row.row
            });
            self.rows.push(Row {
                usage: shifted(row.usage, uses, meter)?,
                ..row.clone()
            });
        }
        Ok(())
    }

    fn join_identities(
        &mut self,
        incoming: &Self,
        copier: Option<&Copier>,
    ) -> Result<(), RunError> {
        if let Some(copier) = copier {
            for (&key, row) in &incoming.row_identities {
                copier.meter.nodes(1)?;
                copier.meter.edges(1)?;
                let comparisons = self
                    .row_identities
                    .len()
                    .checked_add(1)
                    .and_then(|count| count.checked_mul(4))
                    .and_then(|count| u64::try_from(count).ok())
                    .ok_or_else(|| copier.meter.refuse(RunBound::Work))?;
                copier.meter.work(comparisons)?;
                if let Some(old) = self.row_identities.get(&key) {
                    Self::row_equal(old, old, &copier.meter)?;
                }
                if let Some(mut old) =
                    self.row_identities.insert(key, copier.row(row)?)
                {
                    drain_row(&mut old);
                }
            }
        } else {
            self.row_identities.extend(incoming.row_identities.clone());
        }
        Ok(())
    }

    fn append_checked(
        &mut self,
        incoming: &Self,
        copier: Option<&Copier>,
    ) -> Result<(), RunBound> {
        if let Some(copier) = copier {
            copier.meter.nodes(incoming.checked.len())?;
            copier.meter.edges(incoming.checked.len())?;
            for checked in &incoming.checked {
                self.checked.push(typed::DeclaredExpression {
                    origin: source_types::origin(copier, &checked.origin)?,
                    value: checked.value,
                    resolved: Rc::clone(&checked.resolved),
                    typed: Rc::clone(&checked.typed).into(),
                });
            }
        } else {
            self.checked.extend(incoming.checked.iter().cloned());
        }
        Ok(())
    }
}

fn shifted(
    index: usize,
    offset: usize,
    meter: Option<&Rc<RunMeter>>,
) -> Result<usize, RunError> {
    meter.map_or_else(
        || Ok(index + offset),
        |meter| {
            index
                .checked_add(offset)
                .ok_or_else(|| meter.refuse(RunBound::Edges).into())
        },
    )
}
