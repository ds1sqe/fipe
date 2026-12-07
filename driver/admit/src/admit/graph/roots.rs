//! Callable roots: collecting the callables a value holds, checking their
//! parts, and retaining them as contexts of the trace.
use super::super::machine;
use super::{ArgumentSource, EnteredBy, StoredRoots, Trace, ValueSource};
use crate::hir::owned::Forest;
use crate::hir::{self, Type};
use crate::meter::{Locator, RunError, RunMeter};
use crate::value::{typework, Prelude, Value};
use alloc::rc::Rc;
use alloc::vec::Vec;

pub(in super::super) struct CallableRoot<'a> {
    pub(in super::super) value: &'a Value,
    pub(in super::super) expected: Option<Forest>,
    pub(in super::super) meanings: Option<Rc<Forest>>,
}

/// Owned expectations outlive the matcher's work item; values remain borrowed
/// from the untouched event input. Different expectations keep distinct roots.
pub(in super::super) struct InputRoots<'a> {
    pub(in super::super) callables: Vec<CallableRoot<'a>>,
}
impl<'a> InputRoots<'a> {
    pub(in super::super) fn retained(
        value: &'a Value,
        tables: &hir::Tables,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self {
            callables: Vec::new(),
        };
        crate::vm::retained::visit_values(value, meter, |value| {
            machine::value_references(value, tables, meter)?;
            if matches!(value, Value::Function(_)) {
                meter.nodes(1)?;
                meter.edges(1)?;
                roots.callables.push(CallableRoot {
                    value,
                    expected: None,
                    meanings: None,
                });
            }
            Ok(())
        })?;
        Ok(roots)
    }
    pub(in super::super) fn collect(
        value: &'a Value,
        expected: &hir::Type,
        tables: &hir::Tables,
        prelude: &Prelude,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self::typed(value, expected, tables, prelude, meter)?;
        crate::vm::retained::visit_values(value, meter, |value| {
            machine::value_references(value, tables, meter)?;
            let Value::Function(function) = value else {
                return Ok(());
            };
            for root in &roots.callables {
                meter.work(1)?;
                if matches!(root.value,Value::Function(prior) if Rc::ptr_eq(prior,function))
                {
                    return Ok(());
                }
            }
            meter.nodes(1)?;
            meter.edges(1)?;
            roots.callables.push(CallableRoot {
                value,
                expected: None,
                meanings: None,
            });
            Ok(())
        })?;
        Ok(roots)
    }
    pub(super) fn typed(
        value: &'a Value,
        expected: &hir::Type,
        tables: &hir::Tables,
        prelude: &Prelude,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self {
            callables: Vec::new(),
        };
        let matches = machine::visit_typed(
            value,
            expected,
            tables,
            prelude,
            meter,
            |value, expected| {
                if matches!(expected.0.first(), Some(Type::Function { .. })) {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    roots.callables.push(CallableRoot {
                        value,
                        expected: Some(expected),
                        meanings: None,
                    });
                }
                Ok(())
            },
        )?;
        if !matches {
            return Err(RunError::InputMismatch {
                at: Locator::default(),
            });
        }
        Ok(roots)
    }
    /// Validate actual captured and supplied values before any code requirement
    /// can be published. Each new typed callback joins this same bounded queue.
    #[expect(
        clippy::too_many_lines,
        reason = "one bounded queue: each callable's checks feed the callbacks it appends"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(in super::super) fn closure_parts(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        prelude: &Prelude,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let mut index = 0;
        while index < self.callables.len() {
            meter.work(1)?;
            let value = self.callables[index].value;
            let Value::Function(closure) = value else {
                unreachable!("collected callable")
            };
            let expected = self.callables[index]
                .expected
                .as_ref()
                .map(|forest| &forest.0[0]);
            let instantiated = expected.is_some();
            let meanings = machine::closure_context(
                program, shapes, closure, expected, meter,
            )?;
            meter.nodes(2)?;
            let mut prototype = machine::Prototype::new(Rc::clone(meter))?;
            let shape = shapes
                .get(closure.body)
                .and_then(Option::as_ref)
                .ok_or_else(|| RunError::InvalidInputReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
                })?;
            prototype.retain_root(program, shape, closure, &meanings.0)?;
            machine::visit_closure_parts(
                program,
                shapes,
                closure,
                &meanings.0,
                meter,
                |value, ty| {
                    // Opaque retained prototypes are not universal instantiations.
                    // Concrete parts and actual callable expectations remain binding.
                    prototype.retain(
                        value,
                        &ty.0[0],
                        &program.tables.borrow(),
                    )?;
                    let valid = machine::inspect_typed(
                        value,
                        &ty.0[0],
                        &program.tables.borrow(),
                        prelude,
                        meter,
                        |value, expected| {
                            if !matches!(
                                expected.0.first(),
                                Some(hir::Type::Function { .. })
                            ) {
                                return Ok(());
                            }
                            if !instantiated
                                && !machine::concrete_type(
                                    &expected.0[0],
                                    meter,
                                )?
                            {
                                return Ok(());
                            }
                            let mut known = false;
                            for prior in &self.callables {
                                meter.work(1)?;
                                if !matches!((prior.value,value),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b))
                                {
                                    continue;
                                }
                                known = if let Some(prior) = &prior.expected {
                                    typework::types_equal(
                                        &prior.0[0],
                                        &expected.0[0],
                                        meter,
                                    )?
                                } else {
                                    false
                                };
                                if known {
                                    break;
                                }
                            }
                            if !known {
                                meter.nodes(1)?;
                                meter.edges(1)?;
                                self.callables.push(CallableRoot {
                                    value,
                                    expected: Some(expected),
                                    meanings: None,
                                });
                            }
                            Ok(())
                        },
                        |_, _, packed| {
                            Ok(Some((
                                typework::copy_type(
                                    packed.source_type(),
                                    meter,
                                )?,
                                true,
                            )))
                        },
                    )?;
                    if !valid.0 {
                        return Err(RunError::InvalidInputReference {
                            at: Locator {
                                body: Some(closure.body),
                                ..Locator::default()
                            },
                        });
                    }
                    Ok(())
                },
            )?;
            if prototype.settle()? == crate::types::LengthState::Inconsistent
                || !prototype.validate(program, shapes, prelude)?
            {
                return Err(RunError::InvalidInputReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
                });
            }
            meter.nodes(1)?;
            self.callables[index].meanings = Some(Rc::new(meanings));
            index += 1;
        }
        Ok(())
    }
}

impl<'a> Trace<'a> {
    fn retain_roots(
        &mut self,
        roots: &InputRoots<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        self.retain_roots_using(roots, None, meter)
    }
    pub(super) fn retain_roots_using(
        &mut self,
        roots: &InputRoots<'a>,
        entry: Option<(&'a Value, Option<&'a Value>)>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for root in &roots.callables {
            meter.work(1)?;
            let Value::Function(closure) = root.value else {
                unreachable!("collected callable")
            };
            let meanings = root.meanings.as_ref().ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
                }
            })?;
            let origin = (!closure.captures.is_empty()
                || !closure.guards.is_empty())
            .then_some(ValueSource::Value(root.value));
            meter.nodes(1)?;
            meter.edges(closure.filled.len())?;
            let mut arguments = Vec::new();
            for value in &closure.filled {
                meter.nodes(1)?;
                meter.edges(1)?;
                arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                    ValueSource::Value(value)
                ])));
            }
            let entering = entry.is_some_and(|(value, _)| {
                matches!(value, Value::Function(function) if Rc::ptr_eq(function, closure))
            });
            if let Some((_, Some(input))) = entry.filter(|_| entering) {
                meter.nodes(1)?;
                meter.edges(2)?;
                arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                    ValueSource::Value(input)
                ])));
            }
            let context = self.insert(
                closure.body,
                Rc::clone(meanings),
                origin,
                arguments,
                meter,
            )?;
            meter.edges(1)?;
            self.roots.push(context);
            if entering {
                self.enter(context, EnteredBy::Run, meter)?;
                meter.edges(1)?;
                self.applied.push(context);
            } else if self.prepared.is_some_and(|prepared| !prepared.retained())
            {
                // Ordinary proofs require retained roots to be complete too.
                self.enter(context, EnteredBy::Root, meter)?;
            }
        }
        Ok(())
    }
    pub(super) fn retain_stored_roots(
        &mut self,
        value: &'a Value,
        expected: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(1)?;
        for prior in &self.stored_roots {
            meter.work(1)?;
            if core::ptr::eq(prior.value, value)
                && typework::types_equal(&prior.expected.0[0], expected, meter)?
            {
                return Ok(());
            }
        }
        let mut roots = InputRoots::collect(
            value,
            expected,
            &self.program.tables.borrow(),
            &self.prelude,
            meter,
        )?;
        roots.closure_parts(self.program, self.shapes, &self.prelude, meter)?;
        // Retention inserts immutable contexts that this proof never removes.
        self.retain_roots(&roots, meter)?;
        let expected = typework::copy_type(expected, meter)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.work(1)?;
        self.stored_roots.push(StoredRoots { value, expected });
        Ok(())
    }
}
