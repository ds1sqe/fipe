//! Lowering and recording the type arguments of generic uses
//! under the preparation meter.
use super::{hir, Index, InstantiationEvidence, Rc, Source, Type, TypeInput};

impl Index {
    pub fn capture_instantiations(
        &mut self,
        meter: Option<Rc<crate::meter::RunMeter>>,
    ) {
        self.instantiation_meter = meter;
    }

    pub(super) fn instantiation(
        &mut self,
        source: &Source<'_>,
        target: hir::InstantiationTarget,
        arguments: &[Type],
    ) -> Option<InstantiationEvidence> {
        let meter = self.instantiation_meter.as_ref().map(Rc::clone)?;
        let capture = (|| {
            let parameters = {
                let tables = self.store.tables();
                let parameters = match target {
                    hir::InstantiationTarget::Definition(index) => {
                        &tables.definitions[index].parameters
                    }
                    hir::InstantiationTarget::Slot(slot) => {
                        &tables.slots[slot].parameters
                    }
                };
                if parameters.is_empty() && arguments.is_empty() {
                    return Ok(None);
                }
                meter.nodes(3)?;
                meter.edges(
                    parameters
                        .len()
                        .checked_add(arguments.len())
                        .ok_or(crate::meter::RunBound::Edges)?,
                )?;
                meter.work(
                    u64::try_from(parameters.len())
                        .map_err(|_| crate::meter::RunBound::Work)?,
                )?;
                parameters.clone()
            };
            let mut bindings = hir::InstantiationBindings {
                parameters,
                arguments: crate::hir::owned::Forest::default(),
            };
            for ty in arguments {
                bindings.arguments.0.push(self.type_input_with(
                    TypeInput {
                        ty,
                        home: &source.type_home,
                        parameters_home: &source.parameters_home,
                        bindings: &[],
                    },
                    Some(&meter),
                )?);
            }
            Ok::<_, crate::meter::RunBound>(Some((target, Rc::new(bindings))))
        })();
        // A failed proof capture leaves the shared preparation meter exhausted;
        // checked compilation refuses that same bound before running or publishing.
        match capture {
            Ok(evidence) => evidence,
            Err(bound) => {
                meter.refuse(bound);
                None
            }
        }
    }

    pub(super) fn record_instantiation(
        &self,
        node: usize,
        evidence: Option<InstantiationEvidence>,
    ) {
        if let Some((target, bindings)) = evidence {
            if let Some(meter) = &self.instantiation_meter {
                if meter
                    .reserve(crate::meter::Charges {
                        nodes: 1,
                        edges: 3,
                        work: 3,
                        members: 0,
                    })
                    .is_err()
                {
                    return;
                }
            }
            self.store.push_instantiation(hir::Instantiation {
                node,
                target,
                row: None,
                bindings,
            });
        }
    }

    pub(super) fn instantiated_node(
        &mut self,
        source: &Source<'_>,
        span: crate::token::Span,
        ty: &Type,
        kind: hir::Kind,
        evidence: Option<InstantiationEvidence>,
    ) -> usize {
        let node = self.source_node(source, span, ty, kind);
        self.record_instantiation(node, evidence);
        node
    }
}
