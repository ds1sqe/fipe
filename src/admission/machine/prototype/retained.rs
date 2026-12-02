#[cfg(test)]
use crate::admission::machine::closure_context;
use crate::admission::machine::{
    hir, Forest, Prototype, PrototypeNamespace, Rc, Type,
};
use crate::value::{current, typework};
use crate::vm::shape::project_context;

impl<'a> Prototype<'a> {
    #[expect(
        clippy::too_many_lines,
        reason = "one ordered projection of a retained closure's images"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn retained_images(
        &mut self,
        closure: &crate::value::Closure,
        body: &crate::mir::Body,
        shape: &crate::compile::admission::BodyShape,
        meanings: &[Type],
        scope: usize,
        tables: &hir::Tables,
    ) -> Result<(), crate::admission::RunError> {
        let mut retained = None;
        for &(prior, index) in &self.retained {
            self.meter.work(1)?;
            if core::ptr::eq(prior, closure) {
                retained = Some(index);
                break;
            }
        }
        let retained = if let Some(index) = retained {
            index
        } else {
            let index = self.next_scope;
            self.next_scope =
                self.next_scope.checked_add(1).ok_or_else(|| self.limit())?;
            self.meter.edges(1)?;
            self.retained.push((closure, index));
            index
        };
        let (own, local_hidden) = match shape.owner {
            Some(hir::InstantiationTarget::Definition(index)) => (
                tables
                    .definitions
                    .get(index)
                    .ok_or_else(Self::invalid)?
                    .parameters
                    .as_slice(),
                &[][..],
            ),
            Some(hir::InstantiationTarget::Slot(slot)) => (
                tables
                    .slots
                    .get(slot)
                    .ok_or_else(Self::invalid)?
                    .parameters
                    .as_slice(),
                &[][..],
            ),
            None => match &tables
                .nodes
                .get(shape.source_node)
                .ok_or_else(Self::invalid)?
                .kind
            {
                hir::Kind::Function {
                    parameters, hidden, ..
                } => (parameters.as_slice(), hidden.as_slice()),
                _ => (&[][..], &[][..]),
            },
        };
        let work = typework::Work::bounded(Rc::clone(&self.meter));
        for id in body
            .hidden
            .iter()
            .chain(shape.parameters.iter().take(shape.creator))
        {
            let scans = own
                .len()
                .checked_add(local_hidden.len())
                .ok_or_else(|| self.limit())?;
            self.meter
                .work(u64::try_from(scans).map_err(|_| self.limit())?)?;
            if own.contains(id) || local_hidden.contains(id) {
                continue;
            }
            let mut quantified = false;
            if let hir::Kind::Function { captures, .. } =
                &tables.nodes[shape.source_node].kind
            {
                for slot in captures {
                    self.meter.work(1)?;
                    let parameters = &tables
                        .slots
                        .get(*slot)
                        .ok_or_else(Self::invalid)?
                        .parameters;
                    self.meter.work(
                        u64::try_from(parameters.len())
                            .map_err(|_| self.limit())?,
                    )?;
                    if parameters.contains(id) {
                        quantified = true;
                        break;
                    }
                }
            }
            if quantified {
                continue;
            }
            let image = project_context(
                &Type::Parameter(*id),
                body,
                shape,
                meanings,
                tables,
                &work,
            )
            .map_err(|_| {
                self.meter
                    .exhausted()
                    .map_or_else(Self::invalid, Into::into)
            })?;
            self.charge(1, 1, 1)?;
            let mut pending = alloc::vec![&image.0[0]];
            while let Some(part) = pending.pop() {
                self.meter.work(1)?;
                if let Type::Parameter(parameter) = part {
                    let mut known = false;
                    for &(prior, id, _) in &self.images {
                        self.meter.work(1)?;
                        if prior == scope && id == *parameter {
                            known = true;
                            break;
                        }
                    }
                    if !known {
                        self.meter.edges(1)?;
                        self.images.push((scope, *parameter, retained));
                    }
                }
                current::children(part, &mut pending, &work)
                    .map_err(|_| self.limit())?;
            }
        }
        Ok(())
    }
    pub(in crate::admission::machine) fn view(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        closure: &'a crate::value::Closure,
        meanings: &[Type],
        scope: usize,
    ) -> Result<crate::types::SourceTypes, crate::admission::RunError> {
        let body =
            program.bodies.get(closure.body).ok_or_else(Self::invalid)?;
        let shape = shapes
            .get(closure.body)
            .and_then(Option::as_ref)
            .ok_or_else(Self::invalid)?;
        let tables = program.tables.borrow();
        self.retained_images(closure, body, shape, meanings, scope, &tables)?;
        if shape.captures.0.len() != closure.captures.len() {
            return Err(Self::invalid());
        }
        for (value, ty) in closure.captures.iter().zip(&shape.captures.0) {
            self.meter.edges(1)?;
            let ty = self.convert(
                ty,
                PrototypeNamespace::Formal(scope),
                false,
                &tables,
            )?;
            self.obligations.push((value, ty, scope));
        }
        let mut callable =
            shape.callable.0.first().ok_or_else(Self::invalid)?;
        for value in &closure.filled {
            self.meter.work(1)?;
            let Type::Function { parameter, result } = callable else {
                return Err(Self::invalid());
            };
            self.meter.edges(1)?;
            let ty = self.convert(
                parameter,
                PrototypeNamespace::Formal(scope),
                false,
                &tables,
            )?;
            self.obligations.push((value, ty, scope));
            callable = result;
        }
        let result = self.convert(
            callable,
            PrototypeNamespace::Formal(scope),
            false,
            &tables,
        )?;
        // Original formals and already-projected images are disjoint namespaces.
        // An image B is not recursively interpreted as another formal B.
        let count = self.variables.len();
        for index in 0..count {
            self.meter.work(1)?;
            let (known, formal, id, number, var) = self.variables[index];
            if known != scope || !formal {
                continue;
            }
            let work = typework::Work::bounded(Rc::clone(&self.meter));
            let image = project_context(
                &Type::Parameter(id),
                body,
                shape,
                meanings,
                &tables,
                &work,
            )
            .map_err(|_| {
                self.meter
                    .exhausted()
                    .map_or_else(Self::invalid, Into::into)
            })?;
            let image = self.convert(
                &image.0[0],
                PrototypeNamespace::Image(scope),
                number,
                &tables,
            )?;
            if !self.equation(&crate::types::Type::Var(var), &image.0[0])? {
                return Err(Self::invalid());
            }
        }
        Ok(result)
    }
    #[cfg(test)]
    pub(crate) fn compare(
        &mut self,
        required: &Type,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        child: &'a crate::value::Closure,
    ) -> Result<bool, crate::admission::RunError> {
        let scope = self.next_scope;
        self.next_scope =
            self.next_scope.checked_add(1).ok_or_else(|| self.limit())?;
        let required = self.convert(
            required,
            PrototypeNamespace::Image(0),
            false,
            &program.tables.borrow(),
        )?;
        let meanings =
            closure_context(program, shapes, child, None, &self.meter)?;
        let actual = self.view(program, shapes, child, &meanings.0, scope)?;
        self.equation(&required.0[0], &actual.0[0])
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one explicit-stack projection; each arm is one type former"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(in crate::admission::machine) fn projected(
        &self,
        root: &crate::types::Type,
    ) -> Result<Forest, crate::admission::RunError> {
        use crate::types::Type as S;
        enum Job<'a> {
            Read(&'a S),
            Build(&'a S, usize),
        }
        self.charge(2, 1, 1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut built = Forest::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(ty) => {
                    self.charge(1, 1, 1)?;
                    match ty {
                        S::Unit => built.0.push(Type::Unit),
                        // Unsolved scratch variables keep the original open-domain
                        // meaning; they are never published as invocation witnesses.
                        S::Var(var) => {
                            built.0.push(Type::Parameter(var.0 as usize));
                        }
                        S::Rigid(name) => {
                            self.meter.work(
                                u64::try_from(name.len())
                                    .map_err(|_| self.limit())?,
                            )?;
                            if let Some(id) = name
                                .strip_prefix("session")
                                .and_then(|id| id.parse().ok())
                            {
                                built.0.push(Type::Session(id));
                            } else {
                                let id: u32 = name
                                    .strip_prefix("image")
                                    .and_then(|id| id.parse().ok())
                                    .ok_or_else(Self::invalid)?;
                                let mut known = false;
                                for &(_, _, _, _, var) in &self.variables {
                                    self.meter.work(1)?;
                                    if var.0 == id {
                                        known = true;
                                        break;
                                    }
                                }
                                if !known {
                                    return Err(Self::invalid());
                                }
                                built.0.push(Type::Parameter(id as usize));
                            }
                        }
                        S::Number(value) => {
                            let limbs = value.bit_length() / 64 + 1;
                            self.charge(
                                1,
                                limbs,
                                u64::try_from(limbs)
                                    .map_err(|_| self.limit())?,
                            )?;
                            built.0.push(Type::Number(value.clone()));
                        }
                        S::Array { element, length }
                        | S::Function {
                            parameter: element,
                            result: length,
                        } => {
                            self.charge(0, 3, 3)?;
                            pending.push(Job::Build(ty, 2));
                            pending.push(Job::Read(length));
                            pending.push(Job::Read(element));
                        }
                        S::Tuple(parts)
                        | S::Either(parts)
                        | S::Sum(parts)
                        | S::Named {
                            arguments: parts, ..
                        } => {
                            let n = parts.len();
                            let extent =
                                n.checked_add(1).ok_or_else(|| self.limit())?;
                            self.charge(
                                0,
                                extent,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            pending.push(Job::Build(ty, n));
                            for part in parts.iter().rev() {
                                pending.push(Job::Read(part));
                            }
                        }
                        _ => return Err(Self::invalid()),
                    }
                }
                Job::Build(ty, n) => {
                    self.charge(
                        1,
                        n,
                        u64::try_from(n).map_err(|_| self.limit())?,
                    )?;
                    let mut parts =
                        Forest(built.0.split_off(built.0.len() - n));
                    let result = match ty {
                        S::Array { .. } | S::Function { .. } => {
                            self.charge(2, 2, 2)?;
                            let second = alloc::boxed::Box::new(
                                parts.0.pop().expect("second"),
                            );
                            let first = alloc::boxed::Box::new(
                                parts.0.pop().expect("first"),
                            );
                            if matches!(ty, S::Array { .. }) {
                                Type::Array {
                                    element: first,
                                    length: second,
                                }
                            } else {
                                Type::Function {
                                    parameter: first,
                                    result: second,
                                }
                            }
                        }
                        S::Tuple(_) => {
                            Type::Tuple(core::mem::take(&mut parts.0))
                        }
                        S::Either(_) => {
                            Type::Packed(core::mem::take(&mut parts.0))
                        }
                        S::Sum(_) => Type::Sum(core::mem::take(&mut parts.0)),
                        S::Named { name, .. } => {
                            self.meter.work(
                                u64::try_from(name.name.len())
                                    .map_err(|_| self.limit())?,
                            )?;
                            match (&name.origin, name.name.as_str()) {
                                (crate::resolve::Origin::This, "all") => {
                                    Type::All(core::mem::take(&mut parts.0))
                                }
                                (
                                    crate::resolve::Origin::This,
                                    "alternatives",
                                ) => Type::Sum(core::mem::take(&mut parts.0)),
                                (crate::resolve::Origin::This, "not")
                                    if parts.0.len() == 1 =>
                                {
                                    self.charge(1, 1, 1)?;
                                    Type::Not(alloc::boxed::Box::new(
                                        parts.0.pop().expect("not operand"),
                                    ))
                                }
                                (
                                    crate::resolve::Origin::Line(index),
                                    "meaning",
                                ) => Type::Meaning {
                                    index: *index,
                                    arguments: core::mem::take(&mut parts.0),
                                },
                                _ => return Err(Self::invalid()),
                            }
                        }
                        _ => unreachable!("scheduled source constructor"),
                    };
                    built.0.push(result);
                }
            }
        }
        Ok(built)
    }
    pub(crate) fn retain_root(
        &mut self,
        program: &crate::mir::Program,
        shape: &crate::compile::admission::BodyShape,
        closure: &crate::value::Closure,
        meanings: &[Type],
    ) -> Result<(), crate::admission::RunError> {
        let body =
            program.bodies.get(closure.body).ok_or_else(Self::invalid)?;
        self.retained_images(
            closure,
            body,
            shape,
            meanings,
            0,
            &program.tables.borrow(),
        )
    }
    pub(crate) fn retain(
        &mut self,
        value: &'a crate::value::Value,
        ty: &Type,
        tables: &hir::Tables,
    ) -> Result<(), crate::admission::RunError> {
        self.meter.edges(1)?;
        let ty =
            self.convert(ty, PrototypeNamespace::Image(0), false, tables)?;
        self.obligations.push((value, ty, 0));
        Ok(())
    }
}
