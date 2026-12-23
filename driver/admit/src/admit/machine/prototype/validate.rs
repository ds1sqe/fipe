use crate::admit::machine::{
    closure_context, hir, inspect_typed, Forest, ProofStep, Prototype,
    PrototypeNamespace, Rc, Type,
};
use crate::value::typework::{copy_type, types_equal};
use core::ops::ControlFlow;

impl<'a> Prototype<'a> {
    fn solved_source(
        &self,
        subst: &crate::types::Subst,
        source: &crate::types::Type,
    ) -> Result<Forest, crate::admit::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admit::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let solved = subst
            .apply_using(
                source,
                &mut crate::hir::sum::TypeWork::bounded(&mut charge),
            )
            .map_err(|_| self.limit())?;
        self.projected(&solved.0[0])
    }
    fn trial_values(
        &self,
        trial: &crate::types::Subst,
        facts: &[(&'a crate::value::Value, crate::types::SourceTypes)],
        tables: &hir::Tables,
        prelude: &crate::value::Prelude,
        work: &mut crate::hir::sum::TypeWork<'_>,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
    ) -> Result<bool, crate::admit::RunError> {
        self.charge(
            1,
            facts.len(),
            u64::try_from(facts.len()).map_err(|_| self.limit())?,
        )?;
        let mut expected = alloc::vec::Vec::new();
        for (value, ty) in facts {
            self.meter.work(1)?;
            let solved = trial
                .apply_using(&ty.0[0], work)
                .map_err(|_| self.limit())?;
            expected.push((*value, self.projected(&solved.0[0])?));
        }
        for (value, ty, scope) in &self.obligations {
            self.meter.work(1)?;
            let solved = trial
                .apply_using(&ty.0[0], work)
                .map_err(|_| self.limit())?;
            let projected = self.projected(&solved.0[0])?;
            let mut unknown = false;
            let matches = inspect_typed(
                value,
                (&projected.0[0], false),
                tables,
                prelude,
                &self.meter,
                |value, ty| {
                    if !matches!(ty.0.first(), Some(Type::Function { .. })) {
                        return Ok(());
                    }
                    for (prior, expected) in &expected {
                        self.meter.work(1)?;
                        if core::ptr::eq(*prior, value)
                            && types_equal(
                                &expected.0[0],
                                &ty.0[0],
                                &self.meter,
                            )?
                        {
                            return Ok(());
                        }
                    }
                    unknown = true;
                    Ok(())
                },
                |actual, _, _| {
                    for (known, view, source) in schemas {
                        self.meter.work(1)?;
                        if *view == *scope && core::ptr::eq(*known, actual) {
                            return Ok(Some((
                                self.solved_source(trial, &source.0[0])?,
                                false,
                            )));
                        }
                    }
                    Err(Self::invalid())
                },
            )?;
            if !matches.0 || matches.1 {
                return Ok(false);
            }
            if unknown {
                return Err(Self::invalid());
            }
        }
        Ok(true)
    }
    pub(in crate::admit::machine) fn consistent_values_step(
        &mut self,
        callbacks: alloc::vec::Vec<(&'a crate::value::Value, Forest)>,
        tables: &hir::Tables,
        prelude: &crate::value::Prelude,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        position: u64,
    ) -> Result<ProofStep, crate::admit::RunError> {
        self.charge(
            2,
            callbacks.len(),
            u64::try_from(callbacks.len()).map_err(|_| self.limit())?,
        )?;
        let mut facts = alloc::vec::Vec::new();
        for (value, ty) in callbacks {
            self.meter.work(1)?;
            if matches!(ty.0.first(), Some(Type::Function { .. })) {
                let source = self.convert(
                    &ty.0[0],
                    PrototypeNamespace::Solved,
                    false,
                    tables,
                )?;
                facts.push((value, source));
            }
        }
        self.charge(
            1,
            self.variables.len(),
            u64::try_from(self.variables.len()).map_err(|_| self.limit())?,
        )?;
        let numeric = self
            .variables
            .iter()
            .filter_map(|(_, _, _, number, var)| number.then_some(*var))
            .collect::<alloc::vec::Vec<_>>();
        self.meter.nodes(2)?;
        let mut vocabulary = alloc::vec::Vec::new();
        for (id, number) in &self.sessions {
            self.meter.work(1)?;
            if *number {
                self.charge(1, 33, 33)?;
                vocabulary.push(alloc::format!("session{id}"));
            }
        }
        self.charge(
            1,
            vocabulary.len(),
            u64::try_from(vocabulary.len()).map_err(|_| self.limit())?,
        )?;
        let rigids = vocabulary
            .iter()
            .map(alloc::string::String::as_str)
            .collect::<alloc::vec::Vec<_>>();
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admit::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let mut failure = None;
        let result = self.subst.consistency_step_using(
            &numeric,
            &rigids,
            position,
            &mut crate::hir::sum::TypeWork::bounded(&mut charge),
            |trial, work| match self
                .trial_values(trial, &facts, tables, prelude, work, schemas)
            {
                Ok(accepted) => Ok(accepted),
                Err(error) => {
                    failure = Some(error);
                    Err(crate::hir::sum::TypeLimit)
                }
            },
        );
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(match result.map_err(|_| self.limit())? {
            Some(crate::types::LengthState::Settled) => ProofStep::Compatible,
            Some(crate::types::LengthState::Inconsistent) => {
                ProofStep::Contradiction
            }
            Some(crate::types::LengthState::Ambiguous) | None => {
                ProofStep::NumericPending
            }
        })
    }
    pub(crate) fn validate(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        prelude: &crate::value::Prelude,
    ) -> Result<bool, crate::admit::RunError> {
        self.search(|proof, prefix, position, allowance| {
            proof.validate_branch(
                program, shapes, prelude, prefix, position, allowance,
            )
        })
    }
    fn validate_branch(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        prelude: &crate::value::Prelude,
        prefix: &[usize],
        position: u64,
        allowance: u64,
    ) -> Result<ProofStep, crate::admit::RunError> {
        let tables = program.tables.borrow();
        self.meter.nodes(3)?;
        let mut schemas: alloc::vec::Vec<(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )> = alloc::vec::Vec::new();
        let mut chosen: alloc::vec::Vec<(
            &'a crate::value::Value,
            usize,
            Forest,
        )> = alloc::vec::Vec::new();
        let mut facts: alloc::vec::Vec<(&'a crate::value::Value, Forest)> =
            alloc::vec::Vec::new();
        let mut processed = 0;
        let mut spent = 0u64;
        loop {
            // Each pass walks the fixed finite obligation set, then expands its
            // finite typed observations. Appended obligations wait for next pass.
            if spent >= allowance {
                return Ok(ProofStep::Discovering);
            }
            spent += 1;
            // Unification can change a variable's representative. Compare old
            // typed facts in the current substitution, avoiding fresh-use churn.
            self.refresh_facts(&mut facts, &tables)?;
            let observed = self.observe(&schemas, &tables, prelude)?;
            if !observed.unknown.is_empty() {
                self.learn_schemas(observed.unknown, &mut schemas, &tables)?;
                continue;
            }
            if !observed.valid {
                return Ok(ProofStep::Contradiction);
            }
            match self.select_choices(
                observed.choices,
                &mut chosen,
                &schemas,
                prefix,
                &tables,
            )? {
                ControlFlow::Break(step) => return Ok(step),
                ControlFlow::Continue(true) => continue,
                ControlFlow::Continue(false) => {}
            }
            self.learn_facts(observed.fresh, &mut facts)?;
            if processed == facts.len() {
                match self.freeze_sources(&schemas, &prefix[chosen.len()..])? {
                    ProofStep::Compatible => {
                        return self.consistent_values_step(
                            facts, &tables, prelude, &schemas, position,
                        )
                    }
                    step => return Ok(step),
                }
            }
            while processed < facts.len() {
                self.meter.work(1)?;
                let value = facts[processed].0;
                let expected = &facts[processed].1;
                // These IDs are scratch Subst variables, never original IR IDs.
                let holds = if let Type::Array { length, .. } = &expected.0[0] {
                    let crate::value::Value::Seq(values) = value else {
                        unreachable!("typed array domain")
                    };
                    self.length_holds(length, values.len(), &tables)?
                } else {
                    let crate::value::Value::Function(child) = value else {
                        unreachable!("typed callable domain")
                    };
                    self.view_holds(program, shapes, child, expected, &tables)?
                };
                if !holds {
                    return Ok(ProofStep::Contradiction);
                }
                processed += 1;
            }
            if self.settle()? == crate::types::LengthState::Inconsistent {
                return Ok(ProofStep::Contradiction);
            }
        }
    }
    /// Restate each typed fact in the current substitution.
    fn refresh_facts(
        &mut self,
        facts: &mut [(&'a crate::value::Value, Forest)],
        tables: &hir::Tables,
    ) -> Result<(), crate::admit::RunError> {
        for (_, expected) in facts {
            self.meter.work(1)?;
            let source = self.convert(
                &expected.0[0],
                PrototypeNamespace::Solved,
                false,
                tables,
            )?;
            *expected = self.solved_source(&self.subst, &source.0[0])?;
        }
        Ok(())
    }
    /// Inspect every obligation's value against its type in the current
    /// substitution, and collect what the pass observed.
    fn observe(
        &self,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        tables: &hir::Tables,
        prelude: &crate::value::Prelude,
    ) -> Result<Observed<'a>, crate::admit::RunError> {
        self.meter.nodes(3)?;
        let mut observed = Observed {
            fresh: alloc::vec::Vec::new(),
            unknown: alloc::vec::Vec::new(),
            choices: alloc::vec::Vec::new(),
            valid: true,
        };
        for (value, ty, scope) in &self.obligations {
            self.meter.work(1)?;
            let projected = self.solved_source(&self.subst, &ty.0[0])?;
            let inspected = inspect_typed(
                value,
                (&projected.0[0], false),
                tables,
                prelude,
                &self.meter,
                |value, expected| {
                    if matches!(
                        expected.0.first(),
                        Some(Type::Function { .. } | Type::Array { .. })
                    ) {
                        self.meter.edges(1)?;
                        observed.fresh.push((value, expected));
                    }
                    Ok(())
                },
                |actual, parts, packed| {
                    let Some(source) =
                        self.scoped_schema(schemas, actual, *scope)?
                    else {
                        self.meter.edges(1)?;
                        observed.unknown.push((actual, *scope));
                        return Ok(Some((
                            copy_type(packed.source_type(), &self.meter)?,
                            true,
                        )));
                    };
                    let source =
                        self.solved_source(&self.subst, &source.0[0])?;
                    if !self.exact_part(parts, &source.0[0])? {
                        let copied = self.packed_choice(parts)?;
                        self.meter.edges(1)?;
                        observed.choices.push((actual, *scope, copied));
                    }
                    Ok(Some((source, true)))
                },
            )?;
            observed.valid &= inspected.0;
        }
        Ok(observed)
    }
    /// The schema of a packed value in its scope, scanning the known
    /// schemas in order.
    fn scoped_schema<'s>(
        &self,
        schemas: &'s [(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        value: &crate::value::Value,
        scope: usize,
    ) -> Result<Option<&'s crate::types::SourceTypes>, crate::admit::RunError>
    {
        for (known, view, source) in schemas {
            self.meter.work(1)?;
            if *view == scope && core::ptr::eq(*known, value) {
                return Ok(Some(source));
            }
        }
        Ok(None)
    }
    /// Whether one of a packed value's inspected parts is exactly `source`.
    fn exact_part(
        &self,
        parts: &[Type],
        source: &Type,
    ) -> Result<bool, crate::admit::RunError> {
        for part in parts {
            self.meter.work(1)?;
            if types_equal(part, source, &self.meter)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// A packed value's inspected parts, copied as one packed choice.
    fn packed_choice(
        &self,
        parts: &[Type],
    ) -> Result<Forest, crate::admit::RunError> {
        self.charge(
            1,
            parts.len(),
            u64::try_from(parts.len()).map_err(|_| self.limit())?,
        )?;
        let mut copied = Forest(alloc::vec::Vec::new());
        for part in parts {
            let mut copy = copy_type(part, &self.meter)?;
            copied.0.push(copy.0.pop().expect("copied alternative"));
        }
        self.charge(1, 1, 1)?;
        let packed = Type::Packed(core::mem::take(&mut copied.0));
        copied.0.push(packed);
        Ok(copied)
    }
    /// Give each packed value first met in its scope a schema of its own.
    fn learn_schemas(
        &mut self,
        unknown: alloc::vec::Vec<(&'a crate::value::Value, usize)>,
        schemas: &mut alloc::vec::Vec<(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )>,
        tables: &hir::Tables,
    ) -> Result<(), crate::admit::RunError> {
        for (value, scope) in unknown {
            if self.scoped_schema(schemas, value, scope)?.is_some() {
                continue;
            }
            let crate::value::Value::Packed(packed) = value else {
                unreachable!("observed Packed")
            };
            let source =
                self.source_schema(packed.source_type(), scope, tables)?;
            self.meter.edges(1)?;
            schemas.push((value, scope, source));
        }
        Ok(())
    }
    /// Take the branch's choice for each packed value whose part is not
    /// chosen yet. Breaks with the step that ends the branch; continues
    /// with whether a choice was taken.
    fn select_choices(
        &mut self,
        choices: alloc::vec::Vec<(&'a crate::value::Value, usize, Forest)>,
        chosen: &mut alloc::vec::Vec<(&'a crate::value::Value, usize, Forest)>,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        prefix: &[usize],
        tables: &hir::Tables,
    ) -> Result<ControlFlow<ProofStep, bool>, crate::admit::RunError> {
        let mut selected = false;
        for (value, scope, expected) in choices {
            if self.already_chosen(chosen, value, scope, &expected, tables)? {
                continue;
            }
            let Type::Packed(parts) = &expected.0[0] else {
                unreachable!("copied choice")
            };
            let Some(&index) = prefix.get(chosen.len()) else {
                return Ok(ControlFlow::Break(ProofStep::Choice(parts.len())));
            };
            let Some(part) = parts.get(index) else {
                return Ok(ControlFlow::Break(ProofStep::Contradiction));
            };
            if !self.choose(part, value, scope, schemas, tables)? {
                return Ok(ControlFlow::Break(ProofStep::Contradiction));
            }
            self.meter.edges(1)?;
            chosen.push((value, scope, expected));
            selected = true;
        }
        Ok(ControlFlow::Continue(selected))
    }
    /// Whether an earlier choice for the value in its scope still has the
    /// observed type in the current substitution.
    fn already_chosen(
        &mut self,
        chosen: &[(&'a crate::value::Value, usize, Forest)],
        value: &crate::value::Value,
        scope: usize,
        expected: &Forest,
        tables: &hir::Tables,
    ) -> Result<bool, crate::admit::RunError> {
        for (prior, view, ty) in chosen {
            self.meter.work(1)?;
            if *view != scope || !core::ptr::eq(*prior, value) {
                continue;
            }
            let source = self.convert(
                &ty.0[0],
                PrototypeNamespace::Solved,
                false,
                tables,
            )?;
            let projected = self.solved_source(&self.subst, &source.0[0])?;
            if types_equal(&projected.0[0], &expected.0[0], &self.meter)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Unify the chosen part with the value's schema; false on a
    /// contradiction.
    fn choose(
        &mut self,
        part: &Type,
        value: &crate::value::Value,
        scope: usize,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        tables: &hir::Tables,
    ) -> Result<bool, crate::admit::RunError> {
        let required =
            self.convert(part, PrototypeNamespace::Solved, false, tables)?;
        let source = self
            .scoped_schema(schemas, value, scope)?
            .expect("observed scoped source");
        // Keep source borrowed only through the bounded copy, before
        // unification mutates the same original substitution.
        let actual = self.solved_source(&self.subst, &source.0[0])?;
        let actual = self.convert(
            &actual.0[0],
            PrototypeNamespace::Solved,
            false,
            tables,
        )?;
        self.equation(&required.0[0], &actual.0[0])
    }
    /// Record each fresh typed value not already a fact with that type.
    fn learn_facts(
        &self,
        fresh: alloc::vec::Vec<(&'a crate::value::Value, Forest)>,
        facts: &mut alloc::vec::Vec<(&'a crate::value::Value, Forest)>,
    ) -> Result<(), crate::admit::RunError> {
        for (value, expected) in fresh {
            let mut known = false;
            for (prior, ty) in facts.iter() {
                self.meter.work(1)?;
                if core::ptr::eq(*prior, value)
                    && types_equal(&ty.0[0], &expected.0[0], &self.meter)?
                {
                    known = true;
                    break;
                }
            }
            if !known {
                self.meter.edges(1)?;
                facts.push((value, expected));
            }
        }
        Ok(())
    }
    /// Whether an array's length type can equal its actual length.
    fn length_holds(
        &mut self,
        length: &Type,
        count: usize,
        tables: &hir::Tables,
    ) -> Result<bool, crate::admit::RunError> {
        let length =
            self.convert(length, PrototypeNamespace::Solved, true, tables)?;
        self.charge(1, 1, 1)?;
        let actual = crate::types::Type::Number(
            u64::try_from(count).map_err(|_| self.limit())?.into(),
        );
        self.equation(&length.0[0], &actual)
    }
    /// Whether a callable's view, in a fresh scope, can equal its expected
    /// function type.
    fn view_holds(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        child: &'a crate::value::Closure,
        expected: &Forest,
        tables: &hir::Tables,
    ) -> Result<bool, crate::admit::RunError> {
        let expected = self.convert(
            &expected.0[0],
            PrototypeNamespace::Solved,
            false,
            tables,
        )?;
        let scope = self.next_scope;
        self.next_scope =
            self.next_scope.checked_add(1).ok_or_else(|| self.limit())?;
        let meanings =
            closure_context(program, shapes, child, None, &self.meter)?;
        let actual = self.view(program, shapes, child, &meanings.0, scope)?;
        self.equation(&expected.0[0], &actual.0[0])
    }
    pub(crate) fn settle(
        &mut self,
    ) -> Result<crate::types::LengthState, crate::admit::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admit::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        self.subst
            .settle_using(&mut crate::hir::sum::TypeWork::bounded(&mut charge))
            .map_err(|_| self.limit())
    }
}

/// What one pass of [`Prototype::validate_branch`] observed in the
/// obligations' values.
struct Observed<'a> {
    /// Function and array values with their expected types.
    fresh: alloc::vec::Vec<(&'a crate::value::Value, Forest)>,
    /// Packed values with no schema in their scope yet.
    unknown: alloc::vec::Vec<(&'a crate::value::Value, usize)>,
    /// Packed values no inspected part matches exactly, with the parts to
    /// choose from.
    choices: alloc::vec::Vec<(&'a crate::value::Value, usize, Forest)>,
    /// Whether every value inspected as its type.
    valid: bool,
}
