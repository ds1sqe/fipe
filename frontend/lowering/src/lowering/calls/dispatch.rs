//! Rows of the member dispatch tables: each row's target, declared arity,
//! input contract and host use.
use super::super::{hir, home_origin, Index, Source, Type, Vec};
use super::selection::declaration_arity;
use crate::typed::contract::host::IndexedRow;
use alloc::string::ToString;

impl Index {
    pub(in super::super) fn dispatch_rows(&mut self, source: &Source<'_>) {
        for dispatch in &source.typed.dispatch {
            let index =
                self.dispatch[&(dispatch.name.clone(), dispatch.receiverless)];
            for row in &dispatch.rows {
                let host_contract = row.host_contract.clone();
                let (target, instantiation_node) =
                    self.dispatch_target(source, row);
                let row = self.dispatch_row(source, row, target);
                if self.store.tables().dispatch[index].rows.contains(&row) {
                    continue;
                }
                let row_index = self.store.tables().dispatch[index].rows.len();
                if let Some(node) = instantiation_node {
                    self.store.associate_instantiation(
                        node,
                        index,
                        row_index,
                        self.instantiation_meter.as_deref(),
                    );
                }
                if let Some(usage) = host_contract {
                    self.push_host_row(source, usage, index, row_index);
                }
                self.store.push_row(index, row);
            }
        }
    }

    /// Resolve a field, default or direct target and retain
    /// its instantiation node if present.
    fn dispatch_target(
        &mut self,
        source: &Source<'_>,
        row: &crate::typed::DispatchRow,
    ) -> (hir::Implementation, Option<usize>) {
        let mut instantiation_node = None;
        let target =
            if let crate::typed::Selected::Field { index, .. } = row.selected {
                hir::Implementation::Field(index)
            } else if let Some(value) = &row.default {
                let index = self.derived_default(source, value, &row.ty);
                let meanings = self.store.tables().definitions[index]
                    .hidden
                    .iter()
                    .map(|parameter| hir::Type::Parameter(*parameter))
                    .collect();
                hir::Implementation::Definition { index, meanings }
            } else {
                let node = self.selected(
                    source,
                    source.module.span,
                    &row.selected,
                    &row.meanings,
                    &row.ty,
                    None,
                );
                instantiation_node = Some(node);
                match self.store.tables().nodes[node].kind.clone() {
                    hir::Kind::Definition { index, meanings } => {
                        hir::Implementation::Definition { index, meanings }
                    }
                    hir::Kind::Declared(index) => {
                        hir::Implementation::Declared(index)
                    }
                    hir::Kind::Derived { kind, ty } => {
                        hir::Implementation::Derived { kind, ty }
                    }
                    _ => unreachable!("dispatch rows have direct targets"),
                }
            };
        (target, instantiation_node)
    }

    /// Determine a declared target's arity and input contract
    /// before lowering the row types.
    fn dispatch_row(
        &mut self,
        source: &Source<'_>,
        row: &crate::typed::DispatchRow,
        target: hir::Implementation,
    ) -> hir::DispatchRow {
        let declared_arity =
            if matches!(target, hir::Implementation::Declared(_)) {
                let crate::typed::Selected::Declared { origin, site } =
                    &row.selected
                else {
                    unreachable!("declared row")
                };
                Some(declaration_arity(source, origin, *site))
            } else {
                None
            };
        let input_contract = declared_arity.and_then(|arity| {
            self.declared_row_input_contract(source, row, arity)
        });
        hir::DispatchRow {
            input_contract,
            ty: self.source_ty(source, &row.ty),
            declared_arity,
            receiver: self.source_ty(source, &row.receiver),
            receiver_spot: row.receiver_spot,
            argument: row
                .argument
                .as_ref()
                .map(|ty| self.source_ty(source, ty)),
            target,
        }
    }

    /// Rehome and lower the host contract for a new dispatch row.
    fn push_host_row(
        &mut self,
        source: &Source<'_>,
        mut usage: crate::typed::contract::ContractUse,
        index: usize,
        row_index: usize,
    ) {
        usage.callable = usage.callable.rehome(&source.type_home);
        usage.meanings = usage
            .meanings
            .iter()
            .map(|ty| ty.rehome(&source.type_home))
            .collect();
        usage.receiver = usage
            .receiver
            .as_ref()
            .map(|ty| ty.rehome(&source.type_home));
        let callable = self.source_ty(source, &usage.callable);
        let meanings = usage
            .meanings
            .iter()
            .map(|ty| self.source_ty(source, ty))
            .collect();
        self.store.push_host_row(IndexedRow {
            dispatch: index,
            row: row_index,
            usage,
            callable,
            meanings,
        });
    }

    fn declared_row_input_contract(
        &mut self,
        source: &Source<'_>,
        row: &crate::typed::DispatchRow,
        arity: usize,
    ) -> Option<usize> {
        let crate::typed::Selected::Declared { origin, site } = &row.selected
        else {
            return None;
        };
        let receiver = row.receiver_spot?;
        let mut ty = &row.ty;
        let mut parameters = Vec::new();
        let mut labels = Vec::new();
        for _ in 0..arity {
            let Type::Function { parameter, result } = ty else {
                unreachable!("checked declared raw parameters")
            };
            let predicate =
                self.source_predicate(source, parameter, &mut Vec::new());
            let mut pending = alloc::vec![(
                &predicate,
                matches!(&predicate, hir::Predicate::Function { .. })
            )];
            let mut active = false;
            while let Some((part, entry)) = pending.pop() {
                if entry {
                    if let hir::Predicate::Function { parameter, result } = part
                    {
                        pending.push((result, true));
                        pending.push((
                            parameter,
                            matches!(
                                parameter.as_ref(),
                                hir::Predicate::Function { .. }
                            ),
                        ));
                    }
                    continue;
                }
                match part {
                    hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                        pending.extend(parts.iter().map(|part| (part, false)));
                    }
                    hir::Predicate::Not(inner) => pending.push((inner, false)),
                    hir::Predicate::Test { .. }
                    | hir::Predicate::Nonzero { .. } => active = true,
                    hir::Predicate::Function { .. } => (),
                }
            }
            if active {
                labels.push(match parameter.as_ref() {
                    Type::Limited { name, .. } => name.to_string(),
                    other => other.to_string(),
                });
            }
            parameters.push(predicate);
            ty = result;
        }
        if labels.is_empty() {
            return None;
        }
        let receiver_predicate = parameters.remove(receiver);
        parameters.insert(0, receiver_predicate);
        let mut predicate = hir::Predicate::All(Vec::new());
        for parameter in parameters.into_iter().rev() {
            predicate = hir::Predicate::Function {
                parameter: alloc::boxed::Box::new(parameter),
                result: alloc::boxed::Box::new(predicate),
            };
        }
        let entry = hir::Entry {
            path: Vec::new(),
            span: *site,
            namespace: self.namespace(&home_origin(&source.home, origin)),
            label: if labels.len() == 1 {
                labels.remove(0)
            } else {
                row.ty.to_string()
            },
            predicate,
            phase: hir::Phase::Eval,
            frequency: hir::Frequency::PerCall,
            reason: hir::Reason::UnknownInput,
        };
        // Equivalent source rows must share the same entry identity before row dedup.
        let existing = self
            .store
            .tables()
            .entries
            .iter()
            .position(|prior| prior == &entry);
        Some(existing.unwrap_or_else(|| self.store.push_entry(entry)))
    }
}
