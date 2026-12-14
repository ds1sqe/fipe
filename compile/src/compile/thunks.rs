//! Thunks: a call's open spots, a bare member on a value, and a
//! declaration, constructor, member or derived operation as a value.
pub(super) use super::receiver_adapters::{
    input_parameters, merge_parameters, type_parameters,
};
use super::{
    builder::Builder,
    calls::{Arguments, Site, Target},
};
use crate::{
    hir,
    mir::{Operand, Rvalue, Terminator},
};
use alloc::vec::Vec;

/// The first spot that is not the receiver: the overload argument.
pub(super) fn argument_spot(
    count: usize,
    receiver_spot: Option<usize>,
) -> Option<usize> {
    (0..count).find(|spot| Some(*spot) != receiver_spot)
}

impl Builder<'_, '_> {
    /// A declaration, derived `default` or constructor of no spots is
    /// its value: the native's result, the default or the record,
    /// never a thunk.
    pub(super) fn nullary(
        &mut self,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Option<Operand>> {
        Ok({
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            let (arity, target) = match &tables.nodes[node].kind {
                hir::Kind::Declared(index) => (
                    super::Lowering::arity(ty),
                    Target::Static(
                        self.declared(*index)?,
                        Vec::new(),
                        Some(node),
                    ),
                ),
                hir::Kind::Derived { kind, ty: on } => {
                    let mut on = self.lowering.fixed(on)?;
                    (
                        super::Lowering::arity(ty),
                        Target::Static(
                            self.derived(
                                *kind,
                                on.0.pop().expect("derived type"),
                            )?,
                            Vec::new(),
                            None,
                        ),
                    )
                }
                hir::Kind::Constructor {
                    meaning,
                    constructor,
                    fields,
                } => (
                    fields.len(),
                    Target::Construct {
                        meaning: *meaning,
                        constructor: *constructor,
                        fields: fields.clone(),
                    },
                ),
                _ => return Ok(None),
            };
            if arity != 0 {
                return Ok(None);
            }
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let arguments = Arguments {
                args: Vec::new(),
                receiver: None,
                argument: None,
            };
            Some(self.apply(target, arguments, dest, node)?)
        })
    }

    /// The function of a call's open spots: its captures are the
    /// supplied values, its spots the open ones in recorded order; the
    /// defaults run when it is called, reading both.
    pub(super) fn thunk(
        &mut self,
        site: &Site<'_>,
        locals: &[Option<usize>],
        target: Target,
        receiver_spot: Option<usize>,
        argument: Option<crate::hir::owned::Forest>,
    ) -> super::Lowered<Rvalue> {
        Ok({
            let Site {
                node, slots, open, ..
            } = *site;
            let supplied = site.supplied();
            let mut captures: Vec<Operand> = supplied
                .iter()
                .map(|spot| {
                    Operand::Local(locals[*spot].expect("a supplied spot"))
                })
                .collect();
            let mut capture_sources: Vec<_> = supplied
                .iter()
                .map(|spot| super::admission::CaptureSource::Slot(slots[*spot]))
                .collect();
            let (target, callee_capture) = match target {
                Target::Value(operand, _) => {
                    capture_sources.push(
                        super::admission::CaptureSource::Node(site.callee),
                    );
                    captures.push(operand);
                    (None, Some(captures.len() - 1))
                }
                target => (Some(target), None),
            };
            let (parameters, result) = self
                .lowering
                .signature(&self.tables().nodes[node].ty, site.open.len())?;
            let hidden = self.hidden.clone();
            let mut builder =
                Builder::new(self.lowering, node, result, hidden, Vec::new())?;
            builder.captures = captures.len();
            builder.capture_sources = capture_sources;
            builder.binding =
                callee_capture.map(|callee_capture| crate::mir::OpenBinding {
                    callee_capture,
                    open: open.to_vec(),
                });
            builder.count(node)?;
            for (spot, ty) in open.iter().zip(parameters) {
                builder.spot(Some(slots[*spot]), ty)?;
            }
            let inner: Vec<usize> = slots
                .iter()
                .map(|slot| builder.slot_local(*slot))
                .collect::<super::Lowered<Vec<_>>>()?;
            for (position, spot) in supplied.iter().enumerate() {
                builder.assign(
                    inner[*spot],
                    Rvalue::Use(Operand::Capture(position)),
                    node,
                )?;
            }
            for (spot, default) in site.defaults {
                builder.lower_to(*default, Some(inner[*spot]))?;
            }
            let target = target.unwrap_or_else(|| {
                Target::Value(
                    Operand::Capture(
                        callee_capture.expect("a value callee is captured"),
                    ),
                    Some(site.callee),
                )
            });
            let arguments = Arguments {
                args: inner.iter().copied().map(Operand::Local).collect(),
                receiver: receiver_spot.map(|spot| Operand::Local(inner[spot])),
                argument,
            };
            builder.apply(target, arguments, 0, node)?;
            builder.terminate(Terminator::Return, node)?;
            let body = builder.finish(None)?;
            Rvalue::Closure {
                body,
                captures,
                meanings: self.inherited(),
            }
        })
    }

    /// A member read on a value, `p.x`: the member applied to the
    /// receiver; with spots left, a thunk capturing the receiver.
    pub(super) fn member(
        &mut self,
        node: usize,
        member: usize,
        value: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let receiver = self.lower(value)?;
            self.count(node)?;
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            // Binding supplies only the receiver; the adapter's actual body
            // arity decides whether this is a value or a partial function.
            let target = Target::Dispatch {
                member,
                receiver: hir::Receiver::Value(value),
                signature: crate::hir::owned::Forest(alloc::vec![
                    hir::Type::Function {
                        parameter: alloc::boxed::Box::new(
                            self.lowering
                                .copied_type(&tables.nodes[value].ty)?
                        ),
                        result: alloc::boxed::Box::new(
                            self.lowering.copied_type(ty)?
                        ),
                    }
                ]),
            };
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let arguments = Arguments {
                args: alloc::vec![receiver],
                receiver: Some(receiver),
                argument: None,
            };
            self.apply(target, arguments, dest, node)?
        })
    }

    /// A declaration, constructor, member or derived operation as a
    /// value: a thunk of its arity.
    pub(super) fn thunk_of(&mut self, node: usize) -> super::Lowered<Rvalue> {
        Ok({
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            let (arity, target) = match &tables.nodes[node].kind {
                hir::Kind::Declared(index) => (
                    super::Lowering::arity(ty),
                    Target::Static(
                        self.declared(*index)?,
                        Vec::new(),
                        Some(node),
                    ),
                ),
                hir::Kind::Derived { kind, ty: on } => {
                    let mut on = self.lowering.fixed(on)?;
                    (
                        super::Lowering::arity(ty),
                        Target::Static(
                            self.derived(
                                *kind,
                                on.0.pop().expect("derived type"),
                            )?,
                            Vec::new(),
                            None,
                        ),
                    )
                }
                hir::Kind::Dispatch { receiver, member } => (
                    super::Lowering::arity(ty),
                    Target::Dispatch {
                        member: *member,
                        receiver: receiver.clone(),
                        signature: crate::hir::owned::Forest(alloc::vec![self
                            .lowering
                            .copied_type(ty)?]),
                    },
                ),
                hir::Kind::Constructor {
                    meaning,
                    constructor,
                    fields,
                } => (
                    fields.len(),
                    Target::Construct {
                        meaning: *meaning,
                        constructor: *constructor,
                        fields: fields.clone(),
                    },
                ),
                other => unreachable!("a thunk of {other:?}"),
            };
            let receiver_spot = match &target {
                Target::Dispatch {
                    member,
                    receiver: hir::Receiver::Value(_),
                    ..
                } => tables.dispatch[*member]
                    .rows
                    .first()
                    .and_then(|row| row.receiver_spot),
                _ => None,
            };
            let (parameters, result) = self.lowering.signature(ty, arity)?;
            let argument = argument_spot(arity, receiver_spot)
                .map(|spot| self.lowering.fixed(&parameters[spot]))
                .transpose()?;
            let hidden = self.hidden.clone();
            let mut builder =
                Builder::new(self.lowering, node, result, hidden, Vec::new())?;
            builder.count(node)?;
            for ty in parameters {
                builder.spot(None, ty)?;
            }
            let arguments = Arguments {
                args: (1..=arity).map(Operand::Local).collect(),
                receiver: receiver_spot.map(|spot| Operand::Local(spot + 1)),
                argument,
            };
            builder.apply(target, arguments, 0, node)?;
            builder.terminate(Terminator::Return, node)?;
            let body = builder.finish(None)?;
            Rvalue::Closure {
                body,
                captures: Vec::new(),
                meanings: self.inherited(),
            }
        })
    }
}
