//! Calls: supplies, defaults, element supplies, and the callee a call
//! hands its arguments to; open spots and bare members are thunks in
//! `thunks`, a known receiver's row is selected in `dispatch`.
use super::{builder::Builder, thunks::argument_spot};
use crate::typed::lowering::Derived;
use crate::{
    ir,
    mir::{Callee, Operand, Rvalue, Statement, Terminator},
};
use alloc::vec::Vec;

/// What a callee node resolves to before its arguments are known.
pub(super) enum Target {
    /// A callee fixed at compile time, with its witnesses.
    Static(Callee, Vec<ir::Type>, Option<usize>),
    /// A constructor: `fields[spot]` is the physical field each spot fills.
    Construct {
        meaning: usize,
        constructor: usize,
        fields: Vec<usize>,
    },
    /// A member resolved by its receiver: at compile time when the
    /// receiver is concrete, else at run time.
    Dispatch {
        member: usize,
        receiver: ir::Receiver,
        /// Full checked callable, in source argument order.
        signature: crate::value::resource::Forest,
    },
    /// A function value.
    Value(Operand, Option<usize>),
    /// A conversion adapter, by its node.
    Convert(usize),
}
impl Drop for Target {
    fn drop(&mut self) {
        match self {
            Self::Static(callee, meanings, _) => {
                super::admission::drain_callee(callee);
                drop(crate::value::resource::Forest(core::mem::take(meanings)));
            }
            Self::Dispatch {
                receiver: ir::Receiver::Meaning(ty),
                ..
            } => crate::value::resource::Forest::drain(ty),
            Self::Construct { .. }
            | Self::Dispatch { .. }
            | Self::Value(..)
            | Self::Convert(_) => (),
        }
    }
}

/// What a call hands its callee: the spots in order, the receiver's
/// operand for a value dispatch, and the overload argument's type.
pub(super) struct Arguments {
    pub(super) args: Vec<Operand>,
    pub(super) receiver: Option<Operand>,
    pub(super) argument: Option<crate::value::resource::Forest>,
}

/// A call node's recorded parts.
pub(super) struct Site<'a> {
    pub(super) node: usize,
    pub(super) callee: usize,
    pub(super) slots: &'a [usize],
    pub(super) supplies: &'a [ir::Supply],
    pub(super) defaults: &'a [(usize, usize)],
    pub(super) open: &'a [usize],
}

impl Site<'_> {
    /// The spots filled by a supply: not a default and not left open.
    pub(super) fn supplied(&self) -> Vec<usize> {
        (0..self.slots.len())
            .filter(|spot| {
                !self.open.contains(spot)
                    && self
                        .defaults
                        .iter()
                        .all(|(defaulted, _)| defaulted != spot)
            })
            .collect()
    }

    /// The spot a value receiver was supplied to.
    fn receiver_spot(&self, target: &Target) -> Option<usize> {
        match target {
            Target::Dispatch {
                receiver: ir::Receiver::Value(value),
                ..
            } => Some(
                self.supplies
                    .iter()
                    .find(|supply| supply.value == *value)
                    .map(|supply| supply.spot)
                    .expect("a receiver is a supply of its call"),
            ),
            _ => None,
        }
    }
}

impl Builder<'_, '_> {
    /// Resolve a callee node; a static one is counted here, a value is
    /// lowered.
    pub(super) fn callee(&mut self, node: usize) -> super::Lowered<Target> {
        Ok({
            let tables = self.tables();
            match &tables.nodes[node].kind {
                ir::Kind::Definition { index, meanings } => {
                    self.count(node)?;
                    if let Some(body) = self.lowering.function_body(*index)? {
                        Target::Static(
                            Callee::Body(body),
                            meanings
                                .iter()
                                .map(|ty| self.lowering.copied_type(ty))
                                .collect::<super::Lowered<Vec<_>>>()?,
                            Some(node),
                        )
                    } else if self.lowering.generic(*index) {
                        let ty = self
                            .lowering
                            .copied_type(&tables.nodes[node].ty)?;
                        let value = self
                            .generic_value(*index, meanings, &ty, node, None)?;
                        Target::Value(value, Some(node))
                    } else {
                        self.lowering.reach_global(*index);
                        Target::Value(Operand::Global(*index), Some(node))
                    }
                }
                ir::Kind::Declared(index) => {
                    self.count(node)?;
                    Target::Static(
                        self.declared(*index)?,
                        Vec::new(),
                        Some(node),
                    )
                }
                ir::Kind::Derived { kind, ty } => {
                    self.count(node)?;
                    let mut ty = self.lowering.fixed(ty)?;
                    Target::Static(
                        self.derived(*kind, ty.0.pop().expect("derived type"))?,
                        Vec::new(),
                        None,
                    )
                }
                ir::Kind::Constructor {
                    meaning,
                    constructor,
                    fields,
                } => {
                    self.count(node)?;
                    Target::Construct {
                        meaning: *meaning,
                        constructor: *constructor,
                        fields: fields.clone(),
                    }
                }
                ir::Kind::Dispatch { receiver, member } => {
                    self.count(node)?;
                    let signature =
                        self.lowering.copied_forest(&tables.nodes[node].ty)?;
                    let receiver = match receiver {
                        ir::Receiver::Value(value) => {
                            ir::Receiver::Value(*value)
                        }
                        ir::Receiver::Meaning(ty) => ir::Receiver::Meaning(
                            self.lowering.copied_type(ty)?,
                        ),
                    };
                    Target::Dispatch {
                        member: *member,
                        receiver,
                        signature,
                    }
                }
                ir::Kind::Convert { .. } => {
                    self.count(node)?;
                    Target::Convert(node)
                }
                _ => Target::Value(self.lower(node)?, Some(node)),
            }
        })
    }

    /// The prelude's declarations are native; any other namespace's are
    /// the host's.
    pub(super) fn declared(
        &mut self,
        declaration: usize,
    ) -> super::Lowered<Callee> {
        Ok({
            if self.lowering.native(declaration) {
                let label = &self.tables().declarations[declaration].label;
                let walked = super::Lowering::walked_members(label);
                self.lowering.reach_members(walked)?;
                Callee::Native(declaration)
            } else {
                Callee::Host(declaration)
            }
        })
    }

    /// A derived operation walks its value by tag, so the written rows
    /// of its member are reached.
    pub(super) fn derived(
        &mut self,
        kind: Derived,
        ty: ir::Type,
    ) -> super::Lowered<Callee> {
        Ok({
            let member = match kind {
                Derived::Eq => "eq",
                Derived::Cmp => "cmp",
                Derived::Show => "show",
                Derived::Default => "default",
            };
            if let Err(bound) = self.lowering.reach_members(&[member]) {
                drop(crate::value::resource::Forest(alloc::vec![ty]));
                return Err(bound);
            }
            Callee::Derived { kind, ty }
        })
    }

    /// A call with every spot in hand: the terminator, the construction
    /// or the conversion.
    pub(super) fn apply(
        &mut self,
        mut target: Target,
        mut arguments: Arguments,
        dest: usize,
        node: usize,
    ) -> super::Lowered<Operand> {
        Ok({
            let (callee, meanings, source) = match &mut target {
                Target::Static(callee, meanings, source) => (
                    core::mem::replace(callee, Callee::Body(0)),
                    core::mem::take(meanings),
                    *source,
                ),
                Target::Construct {
                    meaning,
                    constructor,
                    fields,
                } => {
                    let count = self.tables().meanings[*meaning].constructors
                        [*constructor]
                        .fields
                        .len();
                    let mut placed: Vec<Option<Operand>> =
                        alloc::vec![None; count];
                    for (spot, arg) in arguments.args.into_iter().enumerate() {
                        placed[fields[spot]] = Some(arg);
                    }
                    let fields = placed
                        .into_iter()
                        .map(|field| field.expect("every field has a spot"))
                        .collect();
                    let rvalue = Rvalue::Construct {
                        meaning: *meaning,
                        constructor: *constructor,
                        fields,
                    };
                    self.assign(dest, rvalue, node)?;
                    return Ok(Operand::Local(dest));
                }
                Target::Dispatch {
                    member,
                    receiver: by,
                    signature,
                } => {
                    let resolved = self.dispatched(
                        *member,
                        by,
                        core::mem::take(signature),
                        &mut arguments,
                        dest,
                        node,
                    )?;
                    let Some(resolved) = resolved else {
                        return Ok(Operand::Local(dest));
                    };
                    (resolved.0, resolved.1, None)
                }
                Target::Value(operand, source) => {
                    (Callee::Value(*operand), Vec::new(), *source)
                }
                Target::Convert(conversion) => {
                    let [value] = arguments.args.as_slice() else {
                        unreachable!("a conversion takes one value")
                    };
                    return self.convert(*conversion, *value, dest);
                }
            };
            let reply = match callee {
                Callee::Host(declaration) => {
                    self.tables().declarations[declaration].reply
                }
                _ => None,
            };
            let mut call = Terminator::Call {
                callee,
                args: arguments.args,
                meanings,
                dest,
                target: 0,
            };
            let prepared = (|| {
                let Terminator::Call { callee, args, .. } = &call else {
                    unreachable!()
                };
                self.record_actual_call(callee, args, source)?;
                self.record_contract_call(node, callee)?;
                self.open(node)
            })();
            let target = match prepared {
                Ok(target) => target,
                Err(bound) => {
                    super::admission::drain_terminator(&mut call);
                    return Err(bound);
                }
            };
            let Terminator::Call { target: block, .. } = &mut call else {
                unreachable!()
            };
            *block = target;
            self.terminate(call, node)?;
            self.switch_to(target);
            if let Some(entry) = reply {
                self.enter_reply(entry, dest, node)?;
            }
            Operand::Local(dest)
        })
    }

    /// A host reply passes its declared result's own limit where the
    /// call returns (09-host).
    fn enter_reply(
        &mut self,
        entry: usize,
        dest: usize,
        node: usize,
    ) -> super::Lowered<()> {
        let tables = self.tables();
        self.lowering
            .reach_predicate(&tables.entries[entry].predicate)?;
        self.emit(
            Statement::Enter {
                entry,
                value: Operand::Local(dest),
            },
            node,
        )
    }

    fn lower_supplies(
        &mut self,
        slots: &[usize],
        supplies: &[ir::Supply],
        open: &[usize],
        target: &Target,
        node: usize,
    ) -> super::Lowered<Vec<Option<usize>>> {
        Ok({
            let locals: Vec<Option<usize>> = (0..slots.len())
                .map(|spot| {
                    let filled = open.is_empty()
                        || supplies.iter().any(|supply| supply.spot == spot);
                    if filled {
                        self.slot_local(slots[spot]).map(Some)
                    } else {
                        Ok(None)
                    }
                })
                .collect::<super::Lowered<Vec<_>>>()?;
            let local = |spot: usize| locals[spot].expect("a filled spot");
            let mut index = 0;
            while index < supplies.len() {
                let supply = &supplies[index];
                if supply.element {
                    let mut elements = Vec::new();
                    while index < supplies.len()
                        && supplies[index].element
                        && supplies[index].spot == supply.spot
                    {
                        elements.push(self.lower(supplies[index].value)?);
                        index += 1;
                    }
                    self.assign(
                        local(supply.spot),
                        Rvalue::Array(elements),
                        node,
                    )?;
                } else {
                    self.lower_to(supply.value, Some(local(supply.spot)))?;
                    index += 1;
                }
                if let Target::Value(Operand::Local(private), _) = *target {
                    self.admit_supply(
                        private,
                        local(supply.spot),
                        supply.spot,
                        node,
                    )?;
                }
            }
            locals
        })
    }

    /// Admit one supplied argument against a value callee's private
    /// local: both go through `Rvalue::Admit` and come back as fields.
    #[inline(never)]
    fn admit_supply(
        &mut self,
        private: usize,
        argument: usize,
        spot: usize,
        node: usize,
    ) -> super::Lowered<()> {
        let tuple_ty = ir::Type::Tuple(alloc::vec![
            self.lowering.copied_type(&self.locals[private].ty)?,
            self.lowering.copied_type(&self.locals[argument].ty)?
        ]);
        let admitted = self.local(tuple_ty, None)?;
        self.assign(
            admitted,
            Rvalue::Admit {
                values: [Operand::Local(private), Operand::Local(argument)],
                spot,
            },
            node,
        )?;
        self.assign(private, Rvalue::Field(Operand::Local(admitted), 0), node)?;
        self.assign(argument, Rvalue::Field(Operand::Local(admitted), 1), node)
    }

    /// A call node: supplies in source order into the call's locals, then
    /// the defaults in recorded order, then the call; open spots make a
    /// thunk.
    pub(super) fn call(
        &mut self,
        site: &Site<'_>,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        // This sits on the recursive path of every nested call, so it holds
        // only the recursion; the work before and after the supplies is in
        // `#[inline(never)]` helpers to keep its debug frame small.
        let Site {
            node,
            callee,
            slots,
            supplies,
            open,
            ..
        } = *site;
        if slots.is_empty() {
            self.count(node)?;
            return self.lower_to(callee, dest);
        }
        let target = self.call_target(site)?;
        // A spot gets a local here when this body fills it: every spot of
        // a full call, only the supplied ones when the rest go to a thunk.
        let locals =
            self.lower_supplies(slots, supplies, open, &target, node)?;
        self.call_finish(site, &locals, target, dest)
    }

    /// The callee a call with spots hands its arguments to, before any
    /// supply is lowered.
    #[inline(never)]
    fn call_target(&mut self, site: &Site<'_>) -> super::Lowered<Target> {
        let Site {
            node,
            callee,
            slots,
            supplies,
            ..
        } = *site;
        Ok({
            let ty = &self.tables().nodes[node].ty;
            let bound_member = matches!(
                &self.tables().nodes[callee].kind,
                ir::Kind::Dispatch {
                    receiver: ir::Receiver::Value(value),
                    ..
                } if !supplies.iter().any(|supply| supply.value == *value)
            );
            // A member already bound its receiver before this call. Lower that
            // member value through its capture thunk, rather than expect the
            // receiver among this call's remaining supplies.
            let mut target = if bound_member {
                Target::Value(self.lower(callee)?, Some(callee))
            } else {
                self.callee(callee)?
            };
            if let Target::Dispatch { signature, .. } = &mut target {
                // The actual Site, including synthetic operators and applied inner
                // calls, owns the supplied formal types and residual result.
                let (_, result) =
                    self.lowering.signature(ty, site.open.len())?;
                let mut callable =
                    crate::value::resource::Forest(alloc::vec![result]);
                for slot in slots.iter().rev() {
                    self.lowering.charge(1, 2, 1)?;
                    let parameter = self
                        .lowering
                        .copied_type(&self.tables().slots[*slot].ty)?;
                    let result = callable.0.pop().expect("residual callable");
                    callable.0.push(ir::Type::Function {
                        parameter: alloc::boxed::Box::new(parameter),
                        result: alloc::boxed::Box::new(result),
                    });
                }
                *signature = callable;
            }
            if let Target::Value(value, source) = target {
                let private = self.local(
                    self.lowering
                        .copied_type(&self.tables().nodes[callee].ty)?,
                    None,
                )?;
                self.assign(private, Rvalue::Use(value), node)?;
                target = Target::Value(Operand::Local(private), source);
            }
            target
        })
    }

    /// A call after its supplies: a complete value prefix, a full call
    /// with its defaults, or a thunk over the open spots.
    #[inline(never)]
    fn call_finish(
        &mut self,
        site: &Site<'_>,
        locals: &[Option<usize>],
        target: Target,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        let Site {
            node,
            slots,
            supplies,
            open,
            ..
        } = *site;
        let ty = &self.tables().nodes[node].ty;
        Ok({
            let local = |spot: usize| locals[spot].expect("a filled spot");
            let receiver_spot = site.receiver_spot(&target);
            let argument = argument_spot(slots.len(), receiver_spot)
                .map(|spot| {
                    self.lowering.fixed(&self.tables().slots[slots[spot]].ty)
                })
                .transpose()?;
            // A value callee already owns its raw arity. Supplying a complete
            // prefix must enter those arguments now, even when its result is partial.
            let prefix = slots.len() - open.len();
            let prefix_value = prefix > 0
                && matches!(target, Target::Value(..))
                && site.defaults.is_empty()
                && !open.is_empty()
                && open.iter().copied().eq(prefix..slots.len())
                && supplies.len() == prefix
                && supplies.iter().all(|supply| !supply.element)
                && (0..prefix).all(|spot| {
                    supplies.iter().any(|supply| supply.spot == spot)
                });
            if prefix_value {
                self.count(node)?;
                let dest = dest.map_or_else(
                    || self.local(self.lowering.copied_type(ty)?, None),
                    Ok,
                )?;
                let arguments = Arguments {
                    args: (0..prefix)
                        .map(|spot| Operand::Local(local(spot)))
                        .collect(),
                    receiver: None,
                    argument,
                };
                return self.apply(target, arguments, dest, node);
            }
            if open.is_empty() {
                for (spot, default) in site.defaults {
                    self.lower_to(*default, Some(local(*spot)))?;
                }
                self.count(node)?;
                let dest = dest.map_or_else(
                    || self.local(self.lowering.copied_type(ty)?, None),
                    Ok,
                )?;
                let args = (0..slots.len())
                    .map(|spot| Operand::Local(local(spot)))
                    .collect();
                let receiver =
                    receiver_spot.map(|spot| Operand::Local(local(spot)));
                let arguments = Arguments {
                    args,
                    receiver,
                    argument,
                };
                return self.apply(target, arguments, dest, node);
            }
            let closure =
                self.thunk(site, locals, target, receiver_spot, argument)?;
            self.count(node)?;
            self.materialize(closure, dest, ty, node)?
        })
    }
}
