use crate::admission::machine::{
    closure_context, hir, inspect_typed, Forest, ProofStep, Prototype,
    PrototypeNamespace, Rc, Type,
};
use crate::value::typework::{copy_type, types_equal};

impl<'a> Prototype<'a> {
    fn solved_source(
        &self,
        subst: &crate::types::Subst,
        source: &crate::types::Type,
    ) -> Result<Forest, crate::admission::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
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
    ) -> Result<bool, crate::admission::RunError> {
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
                &projected.0[0],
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
    pub(in crate::admission::machine) fn consistent_values_step(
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
    ) -> Result<ProofStep, crate::admission::RunError> {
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
                .reserve(crate::admission::Charges {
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
    ) -> Result<bool, crate::admission::RunError> {
        self.search(|proof, prefix, position, allowance| {
            proof.validate_branch(
                program, shapes, prelude, prefix, position, allowance,
            )
        })
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one bounded fixpoint pass over the branch's obligations"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn validate_branch(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
        prelude: &crate::value::Prelude,
        prefix: &[usize],
        position: u64,
        allowance: u64,
    ) -> Result<ProofStep, crate::admission::RunError> {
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
            for (_, expected) in &mut facts {
                self.meter.work(1)?;
                let source = self.convert(
                    &expected.0[0],
                    PrototypeNamespace::Solved,
                    false,
                    &tables,
                )?;
                let meter = Rc::clone(&self.meter);
                let mut charge = |nodes, edges, work| {
                    meter
                        .reserve(crate::admission::Charges {
                            nodes,
                            edges,
                            work,
                            ..Default::default()
                        })
                        .map_err(|_| ())
                };
                let solved = self
                    .subst
                    .apply_using(
                        &source.0[0],
                        &mut crate::hir::sum::TypeWork::bounded(&mut charge),
                    )
                    .map_err(|_| self.limit())?;
                *expected = self.projected(&solved.0[0])?;
            }
            self.meter.nodes(3)?;
            let mut fresh = alloc::vec::Vec::new();
            let mut unknown = alloc::vec::Vec::new();
            let mut choices = alloc::vec::Vec::new();
            let mut valid = true;
            for (value, ty, scope) in &self.obligations {
                self.meter.work(1)?;
                let projected = self.solved_source(&self.subst, &ty.0[0])?;
                let inspected = inspect_typed(
                    value,
                    &projected.0[0],
                    &tables,
                    prelude,
                    &self.meter,
                    |value, expected| {
                        if matches!(
                            expected.0.first(),
                            Some(Type::Function { .. } | Type::Array { .. })
                        ) {
                            self.meter.edges(1)?;
                            fresh.push((value, expected));
                        }
                        Ok(())
                    },
                    |actual, parts, packed| {
                        for (known, view, source) in &schemas {
                            self.meter.work(1)?;
                            if *view != *scope || !core::ptr::eq(*known, actual)
                            {
                                continue;
                            }
                            let source =
                                self.solved_source(&self.subst, &source.0[0])?;
                            let mut exact = false;
                            for part in parts {
                                self.meter.work(1)?;
                                if types_equal(part, &source.0[0], &self.meter)?
                                {
                                    exact = true;
                                    break;
                                }
                            }
                            if !exact {
                                self.charge(
                                    1,
                                    parts.len(),
                                    u64::try_from(parts.len())
                                        .map_err(|_| self.limit())?,
                                )?;
                                let mut copied = Forest(alloc::vec::Vec::new());
                                for part in parts {
                                    let mut copy =
                                        copy_type(part, &self.meter)?;
                                    copied.0.push(
                                        copy.0
                                            .pop()
                                            .expect("copied alternative"),
                                    );
                                }
                                self.charge(1, 1, 1)?;
                                let packed = Type::Packed(core::mem::take(
                                    &mut copied.0,
                                ));
                                copied.0.push(packed);
                                self.meter.edges(1)?;
                                choices.push((actual, *scope, copied));
                            }
                            return Ok(Some((source, true)));
                        }
                        self.meter.edges(1)?;
                        unknown.push((actual, *scope));
                        Ok(Some((
                            copy_type(packed.source_type(), &self.meter)?,
                            true,
                        )))
                    },
                )?;
                valid &= inspected.0;
            }
            if !unknown.is_empty() {
                for (value, scope) in unknown {
                    let mut known = false;
                    for (prior, view, _) in &schemas {
                        self.meter.work(1)?;
                        if *view == scope && core::ptr::eq(*prior, value) {
                            known = true;
                            break;
                        }
                    }
                    if known {
                        continue;
                    }
                    let crate::value::Value::Packed(packed) = value else {
                        unreachable!("observed Packed")
                    };
                    let source = self.source_schema(
                        packed.source_type(),
                        scope,
                        &tables,
                    )?;
                    self.meter.edges(1)?;
                    schemas.push((value, scope, source));
                }
                continue;
            }
            if !valid {
                return Ok(ProofStep::Contradiction);
            }
            let mut selected = false;
            for (value, scope, expected) in choices {
                let mut known = false;
                for (prior, view, ty) in &chosen {
                    self.meter.work(1)?;
                    if *view != scope || !core::ptr::eq(*prior, value) {
                        continue;
                    }
                    let source = self.convert(
                        &ty.0[0],
                        PrototypeNamespace::Solved,
                        false,
                        &tables,
                    )?;
                    let projected =
                        self.solved_source(&self.subst, &source.0[0])?;
                    if types_equal(
                        &projected.0[0],
                        &expected.0[0],
                        &self.meter,
                    )? {
                        known = true;
                        break;
                    }
                }
                if known {
                    continue;
                }
                let Type::Packed(parts) = &expected.0[0] else {
                    unreachable!("copied choice")
                };
                let Some(&index) = prefix.get(chosen.len()) else {
                    return Ok(ProofStep::Choice(parts.len()));
                };
                let Some(part) = parts.get(index) else {
                    return Ok(ProofStep::Contradiction);
                };
                let required = self.convert(
                    part,
                    PrototypeNamespace::Solved,
                    false,
                    &tables,
                )?;
                let mut source = None;
                for candidate in &schemas {
                    self.meter.work(1)?;
                    if candidate.1 == scope && core::ptr::eq(candidate.0, value)
                    {
                        source = Some(candidate);
                        break;
                    }
                }
                let source = source.expect("observed scoped source");
                // Keep source borrowed only through the bounded copy, before
                // unification mutates the same original substitution.
                let actual =
                    self.solved_source(&self.subst, &source.2 .0[0])?;
                let actual = self.convert(
                    &actual.0[0],
                    PrototypeNamespace::Solved,
                    false,
                    &tables,
                )?;
                if !self.equation(&required.0[0], &actual.0[0])? {
                    return Ok(ProofStep::Contradiction);
                }
                self.meter.edges(1)?;
                chosen.push((value, scope, expected));
                selected = true;
            }
            if selected {
                continue;
            }
            for (value, expected) in fresh {
                let mut known = false;
                for (prior, ty) in &facts {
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
                if let Type::Array { length, .. } = &expected.0[0] {
                    let crate::value::Value::Seq(values) = value else {
                        unreachable!("typed array domain")
                    };
                    let length = self.convert(
                        length,
                        PrototypeNamespace::Solved,
                        true,
                        &tables,
                    )?;
                    self.charge(1, 1, 1)?;
                    let actual = crate::types::Type::Number(
                        u64::try_from(values.len())
                            .map_err(|_| self.limit())?
                            .into(),
                    );
                    if !self.equation(&length.0[0], &actual)? {
                        return Ok(ProofStep::Contradiction);
                    }
                } else {
                    let crate::value::Value::Function(child) = value else {
                        unreachable!("typed callable domain")
                    };
                    let expected = self.convert(
                        &expected.0[0],
                        PrototypeNamespace::Solved,
                        false,
                        &tables,
                    )?;
                    let scope = self.next_scope;
                    self.next_scope = self
                        .next_scope
                        .checked_add(1)
                        .ok_or_else(|| self.limit())?;
                    let meanings = closure_context(
                        program,
                        shapes,
                        child,
                        None,
                        &self.meter,
                    )?;
                    let actual =
                        self.view(program, shapes, child, &meanings.0, scope)?;
                    if !self.equation(&expected.0[0], &actual.0[0])? {
                        return Ok(ProofStep::Contradiction);
                    }
                }
                processed += 1;
            }
            if self.settle()? == crate::types::LengthState::Inconsistent {
                return Ok(ProofStep::Contradiction);
            }
        }
    }
    pub(crate) fn settle(
        &mut self,
    ) -> Result<crate::types::LengthState, crate::admission::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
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
