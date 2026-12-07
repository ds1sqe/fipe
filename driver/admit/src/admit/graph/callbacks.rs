//! Native callbacks: the callee views a collection native enters with its
//! collection's sources, and which argument holds that collection.
mod elements;

use super::super::machine;
use super::apply::{Application, CallSite};
use super::data_only::primitive_type;
use super::native_outputs::NativeOutputKind;
use super::{
    invalid, ArgumentSource, CallResult, OperandUse, Trace, ValueSource,
};
use crate::meter::{RunBound, RunError, RunMeter};
use crate::vm::natives::Callback;
use alloc::rc::Rc;
use alloc::vec::Vec;

/// The argument holding a callback native's original collection, as the VM
/// natives read it (`fold init f items`, `sort by desc items`).
pub(super) const fn collection_parameter(callback: Callback) -> usize {
    match callback {
        Callback::Fold | Callback::Sort => 2,
        _ => 1,
    }
}

/// One callback entry: the mapped output slot it fills, and its element.
type CallbackInput<'a> =
    (Option<(usize, Option<usize>)>, Option<ArgumentSource<'a>>);

/// One collection native call as the trace models it: the call's facts, and
/// the callback entries, outputs and results its phases build.
struct CallbackApplication<'s, 'a> {
    at: CallSite<'s>,
    references: &'s [(usize, usize)],
    call: usize,
    callback: Callback,
    invocation: Rc<crate::vm::shape::InvocationShape>,
    /// The callback's argument that holds one element.
    element: usize,
    /// Whether that element is a primitive scalar: the callback is entered
    /// once per collection, with no element source.
    primitive: bool,
    inputs: Vec<CallbackInput<'a>>,
    /// Collections returned unchanged (a record that holds no payload).
    passthrough: Vec<ValueSource<'a>>,
    mapped: Vec<usize>,
    filtered: Vec<usize>,
    /// Whether a collection is data-only and is not enumerated.
    data: bool,
    ready: bool,
    completed: Vec<CallResult>,
    targets: Vec<usize>,
}

impl CallbackApplication<'_, '_> {
    /// Whether the callback walks a sequence's elements.
    const fn sequence(&self) -> bool {
        matches!(
            self.callback,
            Callback::Map | Callback::Filter | Callback::Fold | Callback::Sort
        )
    }

    /// Whether the callback reads the payload of a record of constructor 0
    /// and passes any other record through.
    const fn payload(&self) -> bool {
        matches!(self.callback, Callback::Map | Callback::Then)
    }

    const fn selects(&self) -> bool {
        // Filter and Sort return whole original elements; their callback
        // returns only select or order them.
        matches!(self.callback, Callback::Filter | Callback::Sort)
    }

    /// The output that selects from an input of `input_extent` elements.
    fn selection(&self, input_extent: u64) -> NativeOutputKind {
        if self.callback == Callback::Sort {
            NativeOutputKind::SortSequence { input_extent }
        } else {
            NativeOutputKind::FilterSequence { input_extent }
        }
    }

    const fn input(&self) -> usize {
        collection_parameter(self.callback)
    }
}

/// The use of `operand` just before the call at `at`.
const fn site_operand(
    at: CallSite<'_>,
    operand: crate::mir::Operand,
) -> OperandUse {
    OperandUse {
        default: None,
        context: at.context,
        block: at.site.0,
        before: at.site.1,
        operand,
        fields: Vec::new(),
    }
}

impl<'a> Trace<'a> {
    pub(super) fn native_callback_application(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        at: CallSite<'_>,
        callback: Callback,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let input = collection_parameter(callback);
        let function =
            *at.args.get(callback.parameter()).ok_or_else(invalid)?;
        let collection = *at.args.get(input).ok_or_else(invalid)?;
        let (functions, functions_ready) = self.sources(
            program,
            references,
            site_operand(at, function),
            meter,
        )?;
        let (collections, ready) = self.sources(
            program,
            references,
            site_operand(at, collection),
            meter,
        )?;
        meter.nodes(2)?;
        let invocation = Rc::new(machine::native_callback_shape(
            program, at.shape, callback, meter,
        )?);
        // Each element is the callback's last argument (after Fold's accumulator).
        let element = callback.arity() - 1;
        let primitive = primitive_type(
            invocation.parameters().get(element).ok_or_else(invalid)?,
            &self.prelude,
        );
        let inputs = Vec::new();
        meter.nodes(1)?;
        let passthrough = Vec::new();
        meter.nodes(1)?;
        let mapped = Vec::new();
        meter.nodes(1)?;
        let mut app = CallbackApplication {
            at,
            references,
            call,
            callback,
            invocation,
            element,
            primitive,
            inputs,
            passthrough,
            mapped,
            filtered: Vec::new(),
            data: false,
            ready,
            completed: Vec::new(),
            targets: Vec::new(),
        };
        for source in collections {
            self.collect_source(&mut app, source, program, meter)?;
        }
        meter.nodes(2)?;
        self.data_element(&mut app, program, meter)?;
        // Fold threads one accumulator: its initial value, then each actual
        // callback return. Both are read back through this call's own
        // result, which also holds the initial value for an empty input.
        let accumulator = if callback == Callback::Fold {
            Some(self.fold_accumulator(&mut app, program, meter)?)
        } else {
            None
        };
        let compares = self.finish_outputs(&mut app, program, meter)?;
        let keys = self.enter_callbacks(
            &mut app,
            &functions,
            functions_ready,
            accumulator.as_ref(),
            program,
            meter,
        )?;
        if callback == Callback::Sort
            && compares
            && !primitive_type(app.invocation.result(), &self.prelude)
        {
            let (entered, complete) = self.sort_comparisons(
                program,
                references,
                &app.invocation,
                keys,
                meter,
            )?;
            app.ready &= complete;
            meter.edges(entered.len())?;
            app.targets.extend(entered);
        }
        Ok((app.targets, app.completed, app.ready))
    }

    /// Enter the callback once with a `Data` element for the data-only
    /// collections, or leave the call incomplete.
    fn data_element(
        &self,
        app: &mut CallbackApplication<'_, 'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        // Data-only elements the graph does not enumerate: the callback is
        // entered once with a `Data` element, which holds no callable.
        // Filter and Sort return original (data-only) elements. A Map or
        // Then result made of its returns is data-only too, or unknown, as
        // those returns are not placed in an output.
        let elements = app
            .invocation
            .parameters()
            .get(app.element)
            .ok_or_else(invalid)?;
        // A collection of a written meaning is folded through its `Items`
        // implementation.
        if app.data
            && (!self.data_only(program, elements, meter)?
                || !Self::prelude_arguments(
                    program,
                    app.at.shape.parameters(),
                    meter,
                )?)
        {
            app.ready = false;
        } else if app.data {
            if app.selects()
                || (app.payload()
                    && self.data_only(program, app.at.shape.result(), meter)?)
            {
                meter.edges(1)?;
                app.completed.push(CallResult::Data);
            } else if app.payload() {
                app.ready = false;
            }
            meter.nodes(1)?;
            meter.edges(2)?;
            app.inputs.push((
                None,
                Some(ArgumentSource::Sources(alloc::vec![ValueSource::Data])),
            ));
        }
        Ok(())
    }

    /// Fold's initial values, as results of this call, and the place its
    /// accumulator is read back from; `None` when it carries no source.
    fn fold_accumulator(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<ArgumentSource<'a>>, RunError> {
        let init = *app.at.args.first().ok_or_else(invalid)?;
        let (initial, initial_ready) = self.sources(
            program,
            app.references,
            site_operand(app.at, init),
            meter,
        )?;
        app.ready &= initial_ready;
        for source in initial {
            let output = self.insert_fold_initial(app.call, source, meter)?;
            meter.edges(1)?;
            app.completed.push(CallResult::NativeOutput(output));
        }
        let owner = self.contexts.get(app.at.context).ok_or_else(invalid)?;
        let Some(crate::mir::Terminator::Call { dest, target, .. }) = program
            .bodies
            .get(owner.body)
            .and_then(|body| body.blocks.get(app.at.site.0))
            .map(|block| &block.terminator)
        else {
            return Err(invalid());
        };
        // A primitive scalar accumulator carries no callable
        // provenance, so its place needs no source.
        let accumulator =
            app.invocation.parameters().first().ok_or_else(invalid)?;
        let scalar = primitive_type(accumulator, &self.prelude)
            || self.data_only(program, accumulator, meter)?;
        meter.nodes(1)?;
        Ok((!scalar).then(|| {
            ArgumentSource::Operand(OperandUse {
                default: None,
                context: app.at.context,
                block: *target,
                before: 0,
                operand: crate::mir::Operand::Local(*dest),
                fields: Vec::new(),
            })
        }))
    }

    /// Add the passthrough, filtered and mapped outputs to this call's
    /// results. Returns whether Sort's merge compares keys.
    fn finish_outputs(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        for &source in &app.passthrough {
            let output =
                self.insert_native_output(app.call, source, program, meter)?;
            meter.edges(1)?;
            app.completed.push(CallResult::NativeOutput(output));
        }
        // The merge compares keys only when some input holds two elements;
        // an unknown extent has already left the call incomplete.
        let compares = app.data
            || app.filtered.is_empty()
            || app.filtered.iter().any(|output| {
                self.outputs
                    .get(*output)
                    .and_then(|output| output.kind.selection())
                    .is_none_or(|extent| extent > 1)
            });
        for &output in &app.filtered {
            meter.edges(1)?;
            app.completed.push(CallResult::NativeOutput(output));
        }
        for &output in &app.mapped {
            meter.edges(1)?;
            app.completed.push(CallResult::MappedOutput(output));
        }
        Ok(compares)
    }

    /// Enter the callee views `functions` once per input, after Fold's
    /// `accumulator`. Returns Sort's keys.
    fn enter_callbacks(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        functions: &[ValueSource<'a>],
        functions_ready: bool,
        accumulator: Option<&Option<ArgumentSource<'a>>>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<CallResult>, RunError> {
        let mut keys = Vec::new();
        for (output, input) in core::mem::take(&mut app.inputs) {
            meter.nodes(1)?;
            meter.edges(functions.len())?;
            meter.work(
                u64::try_from(functions.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let mut supplied = Vec::with_capacity(2);
            if let Some(accumulator) = accumulator {
                meter.edges(1)?;
                supplied.push(
                    accumulator
                        .as_ref()
                        .map(|source| source.copied(meter))
                        .transpose()?,
                );
            }
            supplied.push(input);
            let (entered, callback_results, complete) = self.apply_sources(
                program,
                app.references,
                app.at.context,
                Application {
                    shape: &app.invocation,
                    supplied: &supplied,
                },
                functions.to_vec(),
                meter,
            )?;
            if let Some((output, index)) = output {
                self.mapped_results(output, index, &callback_results, meter)?;
            }
            if matches!(app.callback, Callback::Then | Callback::Fold) {
                meter.edges(callback_results.len())?;
                meter.work(
                    u64::try_from(callback_results.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                app.completed.extend(callback_results);
            } else if app.callback == Callback::Sort {
                meter.edges(callback_results.len())?;
                keys.extend(callback_results);
            }
            // Filter's selection provenance remains distinct from callback returns.
            app.ready &= complete && functions_ready && !functions.is_empty();
            meter.edges(entered.len())?;
            meter.work(
                u64::try_from(entered.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            app.targets.extend(entered);
        }
        Ok(keys)
    }
}
