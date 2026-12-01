use super::{
    instantiation_parameters, invocation_context, ir, project_frame,
    project_record, Forest, Rc, Type,
};

/// One actual invocation owns its parameter, result and hidden witness syntax.
/// Parameters precede the result; remaining roots are the selected witnesses.
#[derive(Debug)]
pub struct InvocationShape {
    pub(super) types: Forest,
    pub(super) arity: usize,
    pub(super) instantiation: Option<ir::Instantiation>,
}
impl InvocationShape {
    pub(in crate::vm) fn result_only(result: Type) -> Self {
        Self {
            types: Forest(alloc::vec![result]),
            arity: 0,
            instantiation: None,
        }
    }
    pub(crate) fn parameters(&self) -> &[Type] {
        &self.types.0[..self.arity]
    }
    pub(crate) fn result(&self) -> &Type {
        &self.types.0[self.arity]
    }
    pub(crate) fn witnesses(&self) -> &[Type] {
        &self.types.0[self.arity + 1..]
    }
    pub(in crate::vm) fn selected(
        row: &ir::DispatchRow,
        bindings: &[(usize, Type)],
        arity: usize,
        result: Type,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        use crate::value::Reason;
        work.nodes(1)?;
        let mut types = Forest::default();
        let mut callable = &row.ty;
        for _ in 0..arity {
            work.pay(1)?;
            let Type::Function { parameter, result } = callable else {
                return Err(Reason::Host(
                    "invalid supplied member arity".into(),
                ));
            };
            work.edges(1)?;
            types.0.push(super::resource::substitute_bindings(
                parameter, bindings, tables, work,
            )?);
            callable = result;
        }
        work.edges(1)?;
        types.0.push(result);
        work.edges(bindings.len())?;
        for (_, ty) in bindings {
            let mut copied = super::resource::materialize(
                ty,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut copied.0);
        }
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }
}

impl super::Machine {
    /// Read the compiler's actual formal places at the paused call terminator.
    pub(in crate::vm) fn invocation_shape(
        &self,
        program: &crate::mir::Program,
    ) -> Result<Option<InvocationShape>, crate::value::Reason> {
        if self.admission_shapes.is_empty() {
            return Ok(None);
        }
        let work = self.resource_work().independent();
        let shape = (|| {
            let frame = self
                .frames
                .iter()
                .rev()
                .find_map(|frame| match frame {
                    super::Frame::Body(frame) => Some(frame),
                    super::Frame::Native(_) => None,
                })
                .expect("caller's body");
            let metadata = self
                .admission_shapes
                .get(frame.body)
                .and_then(Option::as_ref)
                .ok_or_else(|| {
                    crate::value::Reason::Host(
                        "missing invocation creation shape".into(),
                    )
                })?;
            invocation_context(
                program,
                (frame.body, frame.block),
                metadata,
                &work,
                &mut |ty| project_frame(self, frame, program, ty, &work),
            )
            .map(Some)
        })();
        shape
    }
}

impl InvocationShape {
    pub(super) fn callable(
        &self,
        work: &super::resource::Work,
        tables: &ir::Tables,
    ) -> Result<Forest, crate::value::Reason> {
        let mut callable = super::resource::materialize(
            self.result(),
            &[],
            &[],
            tables,
            work,
            &mut Ok,
        )?;
        for parameter in self.parameters().iter().rev() {
            work.allocation(1, 2, 2)?;
            let mut parameter = super::resource::materialize(
                parameter,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            let result = callable.0.pop().expect("one result");
            callable.0.push(Type::Function {
                parameter: alloc::boxed::Box::new(
                    parameter.0.pop().expect("one parameter"),
                ),
                result: alloc::boxed::Box::new(result),
            });
        }
        Ok(callable)
    }
}

impl InvocationShape {
    pub(in crate::vm) fn from_callable(
        callable: &Type,
        arity: usize,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        let mut callable = callable;
        let mut types = Forest::default();
        work.allocation(1, work.sum(arity, 1)?, arity)?;
        for _ in 0..arity {
            let Type::Function { parameter, result } = callable else {
                return Err(crate::value::Reason::Host(
                    "invalid checked callback arity".into(),
                ));
            };
            let mut parameter = super::resource::materialize(
                parameter,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut parameter.0);
            callable = result;
        }
        let mut result = super::resource::materialize(
            callable,
            &[],
            &[],
            tables,
            work,
            &mut Ok,
        )?;
        types.0.append(&mut result.0);
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }

    pub(in crate::vm) fn remainder(
        &self,
        applied: usize,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        if applied > self.arity {
            return Err(crate::value::Reason::Host(
                "invalid checked applied arity".into(),
            ));
        }
        let arity = self.arity - applied;
        work.allocation(1, work.sum(arity, 1)?, arity)?;
        let mut types = Forest::default();
        for ty in self.parameters()[applied..]
            .iter()
            .chain(core::iter::once(self.result()))
        {
            let mut copied = super::resource::materialize(
                ty,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut copied.0);
        }
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }
}

impl InvocationShape {
    pub(in crate::vm) fn row(
        location: (usize, usize),
        selected: (&ir::DispatchRow, &[(usize, Type)]),
        arity: usize,
        result: Option<&Type>,
        checked: bool,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Option<Self>, crate::value::Reason> {
        let (row, bindings) = selected;
        if !checked {
            return Ok(None);
        }
        let work = work.independent();
        let actual = tables
            .dispatch
            .get(location.0)
            .and_then(|dispatch| dispatch.rows.get(location.1))
            .ok_or_else(|| {
                crate::value::Reason::Host(
                    "invalid selected row locator".into(),
                )
            })?;
        if !core::ptr::eq(actual, row) {
            return Err(crate::value::Reason::Host(
                "mismatched selected row locator".into(),
            ));
        }
        let prototype;
        let row = if matches!(row.target, ir::Implementation::Field(_)) {
            prototype = field_prototype(row, &work)?;
            &prototype
        } else {
            row
        };
        let mut selected = &row.ty;
        for _ in 0..arity {
            work.proof(1)?;
            let Type::Function { result, .. } = selected else {
                return Err(crate::value::Reason::Host(
                    "invalid selected callable arity".into(),
                ));
            };
            selected = result;
        }
        let mut result = if let Some(result) = result {
            super::resource::materialize(
                result,
                &[],
                &[],
                tables,
                &work,
                &mut Ok,
            )?
        } else {
            Forest(alloc::vec![super::resource::substitute_bindings(
                selected, bindings, tables, &work
            )?])
        };
        let mut shape = Self::selected(
            row,
            bindings,
            arity,
            result.0.pop().expect("selected result"),
            tables,
            &work,
        )?;
        work.proof(
            u64::try_from(tables.instantiations.len())
                .map_err(|_| work.overflow())?
                .saturating_add(1),
        )?;
        if let Some(record) = tables
            .instantiations
            .iter()
            .find(|record| record.row == Some(location))
        {
            let parameters = instantiation_parameters(tables, record, &work)?;
            work.allocation(
                2,
                work.sum(parameters.len(), record.bindings.arguments.0.len())?,
                parameters.len(),
            )?;
            let mut projected = ir::InstantiationBindings {
                parameters: parameters.to_vec(),
                arguments: Forest::default(),
            };
            for ty in &record.bindings.arguments.0 {
                projected.arguments.0.push(
                    super::resource::substitute_bindings(
                        ty, bindings, tables, &work,
                    )?,
                );
            }
            shape.instantiation = Some(ir::Instantiation {
                node: record.node,
                target: record.target,
                row: record.row,
                bindings: Rc::new(projected),
            });
        }
        Ok(Some(shape))
    }
}

/// A field row's `ty` is the projected field value; its call also supplies
/// the receiver, at `receiver_spot`. The row with that callable prototype.
fn field_prototype(
    row: &ir::DispatchRow,
    work: &super::resource::Work,
) -> Result<ir::DispatchRow, crate::value::Reason> {
    let spot = row.receiver_spot.unwrap_or(0);
    let mut peeled = alloc::vec::Vec::new();
    let mut rest = &row.ty;
    for _ in 0..spot {
        work.proof(1)?;
        let Type::Function { parameter, result } = rest else {
            return Err(crate::value::Reason::Host(
                "invalid field receiver spot".into(),
            ));
        };
        peeled.push(parameter);
        rest = result;
    }
    work.allocation(1, work.sum(spot, 1)?, spot)?;
    let mut ty = Type::Function {
        parameter: alloc::boxed::Box::new(row.receiver.clone()),
        result: alloc::boxed::Box::new(rest.clone()),
    };
    for parameter in peeled.into_iter().rev() {
        ty = Type::Function {
            parameter: parameter.clone(),
            result: alloc::boxed::Box::new(ty),
        };
    }
    Ok(ir::DispatchRow { ty, ..row.clone() })
}

impl InvocationShape {
    pub(in crate::vm) fn without_parameter(
        mut self,
        index: usize,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        if index >= self.arity {
            return Err(crate::value::Reason::Host(
                "invalid checked receiver position".into(),
            ));
        }
        work.proof(
            u64::try_from(self.types.0.len()).map_err(|_| work.overflow())?,
        )?;
        let removed = self.types.0.remove(index);
        drop(Forest(alloc::vec![removed]));
        self.arity -= 1;
        Ok(self)
    }
}

fn project_instantiation(
    machine: &super::Machine,
    frame: &super::BodyFrame,
    program: &crate::mir::Program,
    record: &ir::Instantiation,
    work: &super::resource::Work,
) -> Result<ir::Instantiation, crate::value::Reason> {
    let work = work.independent();
    project_record(record, &program.tables.borrow(), &work, &mut |ty| {
        project_frame(machine, frame, program, ty, &work)
    })
}

impl super::Machine {
    pub(in crate::vm) fn closure_instantiation(
        &self,
        program: &crate::mir::Program,
    ) -> Result<Option<ir::Instantiation>, crate::value::Reason> {
        if self.admission_shapes.is_empty() {
            return Ok(None);
        }
        let Some(super::Frame::Body(frame)) = self.frames.last() else {
            return Err(crate::value::Reason::Host(
                "missing checked closure creator".into(),
            ));
        };
        let shape = self
            .admission_shapes
            .get(frame.body)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                crate::value::Reason::Host(
                    "missing checked closure shape".into(),
                )
            })?;
        let work = self.resource_work().independent();
        work.proof(
            u64::try_from(shape.creations.len())
                .map_err(|_| work.overflow())?
                .saturating_add(1),
        )?;
        shape
            .creations
            .iter()
            .find(|(position, _)| *position == (frame.block, frame.statement))
            .map(|(_, record)| {
                project_instantiation(self, frame, program, record, &work)
            })
            .transpose()
    }
}
