//! Thawing a graph: importing its nodes child-first, and attaching the new
//! owners to the producers they belong to.
use super::{Base, Graph, Import, Local, Owner, Product, Result};
use crate::meter::transfer::{invalid, TransferMeter};
use alloc::{rc::Rc, vec::Vec};

impl<F> Graph<F> {
    pub(super) fn import<'m>(
        &mut self,
        meter: &'m mut TransferMeter,
    ) -> Result<Import<'m>> {
        self.import_from(meter, None, false)
    }
    // A cache entry's first ordinals are the nodes of its decoded base.
    fn import_from<'m>(
        &mut self,
        meter: &'m mut TransferMeter,
        base: Option<&Base>,
        moving: bool,
    ) -> Result<Import<'m>> {
        let mut input = Import {
            meter,
            locals: Vec::new(),
            depth: 0,
            moving,
        };
        let offset = base.map_or(0, |base| base.locals.len());
        input.meter.grow(
            &mut input.locals,
            offset.checked_add(self.nodes.len()).ok_or_else(invalid)?,
        )?;
        for local in base.iter().flat_map(|base| &base.locals) {
            input
                .locals
                .push(local.as_ref().ok_or_else(invalid)?.share());
        }
        for (index, node) in self.nodes.iter_mut().enumerate() {
            let index = offset + index;
            // Data references already resolve against this child-first prefix
            // during Value::thaw. Source products can contain opaque ordinals.
            if !input.meter.data_only() {
                node.refs(&mut |child| {
                    input.meter.work(1)?;
                    let Some(child) = child else {
                        return Ok(());
                    };
                    input.meter.edges(1)?;
                    if child < index {
                        Ok(())
                    } else {
                        Err(invalid())
                    }
                })?;
            }
            let local = node.thaw(&mut input)?;
            input.locals.push(local);
        }
        Ok(input)
    }
}

impl Import<'_> {
    pub(super) fn attach(
        &mut self,
        producer: &crate::admit::producer::Producer,
    ) -> Result<()> {
        for local in &self.locals {
            self.meter.work(1)?;
            if let Local::Catalog(catalog) = local {
                if !producer.transfer_catalog_valid(catalog, self.meter)? {
                    return Err(invalid());
                }
            }
        }
        let mut metadata = Vec::new();
        let mut producers = Vec::new();
        self.meter.grow(&mut metadata, self.locals.len())?;
        self.meter.grow(&mut producers, self.locals.len())?;
        self.meter.allocation::<SourceOwner>(1)?;
        self.meter.allocation::<usize>(2)?;
        self.meter.work(self.locals.len())?;
        for local in self.locals.drain(..) {
            match local {
                Local::Producer(value) => producers.push(value),
                Local::Code(value) => drop(value),
                value => metadata.push(value),
            }
        }
        let owner = Rc::new(SourceOwner(metadata));
        self.meter.work(producers.len())?;
        for producer in producers {
            producer.transfer_attach(Rc::clone(&owner));
        }
        Ok(())
    }
}

impl Import<'_> {
    fn attach_entry(&mut self, offset: usize) -> Result<()> {
        let producers: Vec<_> = self.locals[offset..]
            .iter()
            .filter_map(|local| match local {
                Local::Producer(value) => Some(Rc::clone(value)),
                _ => None,
            })
            .collect();
        if producers.is_empty() {
            return Ok(());
        }
        for local in &self.locals[offset..] {
            if let Local::Catalog(catalog) = local {
                for producer in &producers {
                    if !producer.transfer_catalog_valid(catalog, self.meter)? {
                        return Err(invalid());
                    }
                }
            }
        }
        let metadata: Vec<_> = self
            .locals
            .drain(offset..)
            .filter(|local| {
                !matches!(local, Local::Producer(_) | Local::Code(_))
            })
            .collect();
        let owner = Rc::new(SourceOwner(metadata));
        for producer in producers {
            producer.transfer_attach(Rc::clone(&owner));
        }
        Ok(())
    }
}
/// Destination-local cleanup ownership, never part of a Send packet.
/// It excludes Code/Producer nodes so the producer cannot own itself.
pub struct SourceOwner(Vec<Local>);
impl Drop for SourceOwner {
    fn drop(&mut self) {
        while let Some(value) = self.0.pop() {
            value.release();
        }
    }
}

/// Thaw a decoded cache entry over its decoded base, consuming it. Its
/// producers own its other new nodes, as an imported snapshot's producer
/// does.
pub fn thaw_entry<T: Product>(
    mut graph: Graph<T::Owned>,
    base: Option<&Base>,
    meter: &mut TransferMeter,
) -> Result<(T, Base)> {
    let offset = base.map_or(0, Base::len);
    let mut input = graph.import_from(meter, base, true)?;
    let mut value = Owner::new(T::thaw(&mut graph.root, &mut input)?);
    let next = Base::decoded(&input.locals);
    input.attach_entry(offset)?;
    Ok((value.take(), next))
}
