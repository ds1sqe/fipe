use crate::admission::machine::{
    hir, ProofStep, Prototype, PrototypeNamespace, Rc, Type,
};

impl<'a> Prototype<'a> {
    #[expect(
        clippy::too_many_lines,
        reason = "one explicit-stack conversion; each arm is one type former"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(in crate::admission::machine) fn convert(
        &mut self,
        root: &Type,
        namespace: PrototypeNamespace,
        number: bool,
        tables: &hir::Tables,
    ) -> Result<crate::types::SourceTypes, crate::admission::RunError> {
        use crate::types::{SourceTypes, Type as S};
        enum Job<'a> {
            Read(&'a Type, bool),
            Build(&'a Type, bool, usize),
        }
        self.charge(2, 1, 1)?;
        let mut pending = alloc::vec![Job::Read(root, number)];
        let mut built = SourceTypes::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(ty, number) => {
                    self.charge(1, 1, 1)?;
                    match ty {
                        Type::Parameter(id) => {
                            let var = match namespace {
                                PrototypeNamespace::Formal(scope) => {
                                    self.variable(scope, true, *id, number)?
                                }
                                PrototypeNamespace::Image(scope) => {
                                    self.variable(scope, false, *id, number)?
                                }
                                PrototypeNamespace::Solved => {
                                    let var = crate::types::Var(
                                        u32::try_from(*id)
                                            .map_err(|_| Self::invalid())?,
                                    );
                                    let mut known = false;
                                    for &(_, _, _, kind, prior) in
                                        &self.variables
                                    {
                                        self.meter.work(1)?;
                                        if prior == var {
                                            if kind != number {
                                                return Err(Self::invalid());
                                            }
                                            known = true;
                                            break;
                                        }
                                    }
                                    if !known {
                                        return Err(Self::invalid());
                                    }
                                    var
                                }
                            };
                            built.0.push(S::Var(var));
                        }
                        Type::Session(id) => {
                            let mut known = false;
                            for &(prior, kind) in &self.sessions {
                                self.meter.work(1)?;
                                if prior == *id {
                                    if kind != number {
                                        return Err(Self::invalid());
                                    }
                                    known = true;
                                    break;
                                }
                            }
                            if !known {
                                self.meter.edges(1)?;
                                self.sessions.push((*id, number));
                            }
                            let fixed = tables
                                .session_meanings
                                .get(*id)
                                .ok_or_else(Self::invalid)?;
                            if let Some(fixed) = fixed {
                                pending.push(Job::Read(fixed, number));
                            } else {
                                self.charge(1, 32, 32)?;
                                built.0.push(S::Rigid(alloc::format!(
                                    "session{id}"
                                )));
                            }
                        }
                        Type::Number(value) if number => {
                            let limbs = value.bit_length() / 64 + 1;
                            self.charge(
                                1,
                                limbs,
                                u64::try_from(limbs)
                                    .map_err(|_| self.limit())?,
                            )?;
                            built.0.push(S::Number(value.clone()));
                        }
                        Type::Unit if !number => built.0.push(S::Unit),
                        Type::Array { element, length } if !number => {
                            self.charge(0, 3, 3)?;
                            pending.push(Job::Build(ty, false, 2));
                            pending.push(Job::Read(length, true));
                            pending.push(Job::Read(element, false));
                        }
                        Type::Function { parameter, result } if !number => {
                            self.charge(0, 3, 3)?;
                            pending.push(Job::Build(ty, false, 2));
                            pending.push(Job::Read(result, false));
                            pending.push(Job::Read(parameter, false));
                        }
                        Type::Not(inner) if !number => {
                            self.charge(0, 2, 2)?;
                            pending.push(Job::Build(ty, false, 1));
                            pending.push(Job::Read(inner, false));
                        }
                        Type::Meaning { index, arguments } if !number => {
                            let meaning = tables
                                .meanings
                                .get(*index)
                                .ok_or_else(Self::invalid)?;
                            if meaning.parameter_kinds.len()
                                != meaning.parameters.len()
                                || meaning.parameters.len() != arguments.len()
                            {
                                return Err(Self::invalid());
                            }
                            let n = arguments.len();
                            let extent =
                                n.checked_add(1).ok_or_else(|| self.limit())?;
                            self.charge(
                                0,
                                extent,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            pending.push(Job::Build(ty, false, n));
                            for (part, is_type) in arguments
                                .iter()
                                .zip(&meaning.parameter_kinds)
                                .rev()
                            {
                                pending.push(Job::Read(part, !is_type));
                            }
                        }
                        Type::Tuple(parts)
                        | Type::Packed(parts)
                        | Type::All(parts)
                        | Type::Sum(parts)
                            if !number || matches!(ty, Type::Sum(_)) =>
                        {
                            let n = parts.len();
                            let extent =
                                n.checked_add(1).ok_or_else(|| self.limit())?;
                            self.charge(
                                0,
                                extent,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            pending.push(Job::Build(ty, number, n));
                            for part in parts.iter().rev() {
                                pending.push(Job::Read(part, number));
                            }
                        }
                        _ => return Err(Self::invalid()),
                    }
                }
                Job::Build(ty, number, n) => {
                    self.charge(
                        1,
                        n,
                        u64::try_from(n).map_err(|_| self.limit())?,
                    )?;
                    let mut parts =
                        SourceTypes(built.0.split_off(built.0.len() - n));
                    let result = match ty {
                        Type::Array { .. } | Type::Function { .. } => {
                            self.charge(2, 2, 2)?;
                            let second = alloc::boxed::Box::new(
                                parts.0.pop().expect("second child"),
                            );
                            let first = alloc::boxed::Box::new(
                                parts.0.pop().expect("first child"),
                            );
                            if matches!(ty, Type::Array { .. }) {
                                S::Array {
                                    element: first,
                                    length: second,
                                }
                            } else {
                                S::Function {
                                    parameter: first,
                                    result: second,
                                }
                            }
                        }
                        Type::Tuple(_) => {
                            S::Tuple(core::mem::take(&mut parts.0))
                        }
                        Type::Packed(_) => {
                            S::Either(core::mem::take(&mut parts.0))
                        }
                        Type::Sum(_) if number => {
                            S::Sum(core::mem::take(&mut parts.0))
                        }
                        Type::Meaning { index, .. } => {
                            self.nominal("meaning", Some(*index), &mut parts)?
                        }
                        Type::All(_) => {
                            self.nominal("all", None, &mut parts)?
                        }
                        Type::Not(_) => {
                            self.nominal("not", None, &mut parts)?
                        }
                        Type::Sum(_) => {
                            self.nominal("alternatives", None, &mut parts)?
                        }
                        _ => unreachable!("scheduled constructor"),
                    };
                    built.0.push(result);
                }
            }
        }
        Ok(built)
    }
    pub(in crate::admission::machine) fn source_schema(
        &mut self,
        root: &Type,
        scope: usize,
        tables: &hir::Tables,
    ) -> Result<crate::types::SourceTypes, crate::admission::RunError> {
        self.convert(root, PrototypeNamespace::Image(scope), false, tables)
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one proof step: collect the sources, class them, then freeze them in order"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(in crate::admission::machine) fn freeze_sources(
        &mut self,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        prefix: &[usize],
    ) -> Result<ProofStep, crate::admission::RunError> {
        use crate::types::{Type as S, Var};
        self.charge(2, 0, 1)?;
        let mut sources: alloc::vec::Vec<(usize, Var, bool)> =
            alloc::vec::Vec::new();
        let mut pending = alloc::vec::Vec::new();
        for (_, _, source) in schemas {
            self.meter.edges(1)?;
            pending.push(&source.0[0]);
            while let Some(part) = pending.pop() {
                self.meter.work(1)?;
                match part {
                    S::Var(var) => {
                        let mut known = false;
                        for &(_, prior, _) in &sources {
                            self.meter.work(1)?;
                            if prior == *var {
                                known = true;
                                break;
                            }
                        }
                        if known {
                            continue;
                        }
                        let mut origin = None;
                        for &(scope, formal, _, number, prior) in
                            &self.variables
                        {
                            self.meter.work(1)?;
                            if prior == *var && !formal {
                                origin = Some((scope, number));
                                break;
                            }
                        }
                        let (origin, number) =
                            origin.ok_or_else(Self::invalid)?;
                        self.meter.edges(1)?;
                        sources.push((origin, *var, number));
                    }
                    S::Array { element, length }
                    | S::Function {
                        parameter: element,
                        result: length,
                    } => {
                        self.charge(0, 2, 2)?;
                        pending.push(length);
                        pending.push(element);
                    }
                    S::Tuple(parts)
                    | S::Either(parts)
                    | S::Sum(parts)
                    | S::Named {
                        arguments: parts, ..
                    } => {
                        self.charge(
                            0,
                            parts.len(),
                            u64::try_from(parts.len())
                                .map_err(|_| self.limit())?,
                        )?;
                        pending.extend(parts.iter().rev());
                    }
                    S::Unit | S::Number(_) | S::Rigid(_) => {}
                    _ => return Err(Self::invalid()),
                }
            }
        }
        self.meter.nodes(1)?;
        let mut classes: alloc::vec::Vec<(usize, Var, Var)> =
            alloc::vec::Vec::new();
        for &(origin, var, number) in &sources {
            self.meter.work(1)?;
            if number {
                continue;
            }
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
            let applied = self
                .subst
                .apply_using(
                    &S::Var(var),
                    &mut crate::hir::sum::TypeWork::bounded(&mut charge),
                )
                .map_err(|_| self.limit())?;
            let S::Var(representative) = &applied.0[0] else {
                return Ok(ProofStep::Contradiction);
            };
            for &(prior, _, class) in &classes {
                self.meter.work(1)?;
                if prior == origin && class == *representative {
                    return Ok(ProofStep::Contradiction);
                }
            }
            self.meter.edges(1)?;
            classes.push((origin, var, *representative));
        }
        for (index, &(_, source, representative)) in classes.iter().enumerate()
        {
            let mut known = false;
            for &(_, _, prior) in &classes[..index] {
                self.meter.work(1)?;
                if prior == representative {
                    known = true;
                    break;
                }
            }
            if known {
                continue;
            }
            self.charge(1, 32, 32)?;
            let rigid = S::Rigid(alloc::format!("image{}", source.0));
            if !self.equation(&S::Var(representative), &rigid)? {
                return Ok(ProofStep::Contradiction);
            }
        }
        // Original numeric variables can already denote sums. Assign their
        // identities, leaving the original equations to prove those sums.
        self.meter.nodes(2)?;
        let mut groups: alloc::vec::Vec<Var> = alloc::vec::Vec::new();
        let mut assigned = alloc::vec::Vec::new();
        let mut cursor = 0;
        for &(origin, var, number) in &sources {
            self.meter.work(1)?;
            if !number {
                continue;
            }
            self.meter.nodes(1)?;
            let mut options = alloc::vec::Vec::new();
            for group in 0..groups.len() {
                self.meter.work(1)?;
                let mut occupied = false;
                for &(prior, prior_group) in &assigned {
                    self.meter.work(1)?;
                    if prior == origin && prior_group == group {
                        occupied = true;
                        break;
                    }
                }
                if !occupied {
                    self.meter.edges(1)?;
                    options.push(group);
                }
            }
            let choice = if options.is_empty() {
                0
            } else {
                let count =
                    options.len().checked_add(1).ok_or_else(|| self.limit())?;
                let Some(&choice) = prefix.get(cursor) else {
                    return Ok(ProofStep::Choice(count));
                };
                cursor += 1;
                if choice >= count {
                    return Ok(ProofStep::Contradiction);
                }
                choice
            };
            let group = if choice == 0 {
                self.meter.edges(1)?;
                let group = groups.len();
                groups.push(var);
                group
            } else {
                options[choice - 1]
            };
            self.meter.edges(1)?;
            assigned.push((origin, group));
            self.charge(1, 32, 32)?;
            let rigid = S::Rigid(alloc::format!("image{}", groups[group].0));
            if !self.equation(&S::Var(var), &rigid)? {
                return Ok(ProofStep::Contradiction);
            }
        }
        Ok(ProofStep::Compatible)
    }
}
