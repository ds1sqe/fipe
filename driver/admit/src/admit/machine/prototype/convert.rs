use crate::admit::machine::{
    hir, ProofStep, Prototype, PrototypeNamespace, Rc, Type,
};

/// One step of [`Prototype::convert`]'s explicit stack: read a part in the
/// type or numeric domain, or build a former from its last `n` results.
enum Job<'t> {
    Read(&'t Type, bool),
    Build(&'t Type, bool, usize),
}

/// A schema variable: its image's scope, the variable, and whether it is
/// numeric.
type ImageSource = (usize, crate::types::Var, bool);
/// A type source: its image's scope, the variable, and its representative.
type SourceClass = (usize, crate::types::Var, crate::types::Var);

impl<'a> Prototype<'a> {
    pub(in crate::admit::machine) fn convert(
        &mut self,
        root: &Type,
        namespace: PrototypeNamespace,
        number: bool,
        tables: &hir::Tables,
    ) -> Result<crate::types::SourceTypes, crate::admit::RunError> {
        self.charge(2, 1, 1)?;
        let mut pending = alloc::vec![Job::Read(root, number)];
        let mut built = crate::types::SourceTypes::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(ty, number) => self.convert_part(
                    ty,
                    number,
                    namespace,
                    tables,
                    &mut pending,
                    &mut built,
                )?,
                Job::Build(ty, number, n) => {
                    let former =
                        self.converted_former(ty, number, n, &mut built)?;
                    built.0.push(former);
                }
            }
        }
        Ok(built)
    }
    /// Read one part: a leaf is converted onto `built`, a session with a
    /// fixed meaning schedules the read of that meaning, and a former
    /// schedules its own build to run after its children's reads.
    fn convert_part<'t>(
        &mut self,
        ty: &'t Type,
        number: bool,
        namespace: PrototypeNamespace,
        tables: &'t hir::Tables,
        pending: &mut alloc::vec::Vec<Job<'t>>,
        built: &mut crate::types::SourceTypes,
    ) -> Result<(), crate::admit::RunError> {
        use crate::types::Type as S;
        self.charge(1, 1, 1)?;
        match ty {
            Type::Parameter(id) => {
                let var = self.parameter_variable(*id, namespace, number)?;
                built.0.push(S::Var(var));
            }
            Type::Session(id) => {
                self.record_session(*id, number)?;
                let fixed = tables
                    .session_meanings
                    .get(*id)
                    .ok_or_else(Self::invalid)?;
                if let Some(fixed) = fixed {
                    pending.push(Job::Read(fixed, number));
                } else {
                    self.charge(1, 32, 32)?;
                    built.0.push(S::Rigid(alloc::format!("session{id}")));
                }
            }
            Type::Number(value) if number => {
                let limbs = value.bit_length() / 64 + 1;
                self.charge(
                    1,
                    limbs,
                    u64::try_from(limbs).map_err(|_| self.limit())?,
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
                let meaning =
                    tables.meanings.get(*index).ok_or_else(Self::invalid)?;
                if meaning.parameter_kinds.len() != meaning.parameters.len()
                    || meaning.parameters.len() != arguments.len()
                {
                    return Err(Self::invalid());
                }
                let n = arguments.len();
                let extent = n.checked_add(1).ok_or_else(|| self.limit())?;
                self.charge(
                    0,
                    extent,
                    u64::try_from(extent).map_err(|_| self.limit())?,
                )?;
                pending.push(Job::Build(ty, false, n));
                for (part, is_type) in
                    arguments.iter().zip(&meaning.parameter_kinds).rev()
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
                let extent = n.checked_add(1).ok_or_else(|| self.limit())?;
                self.charge(
                    0,
                    extent,
                    u64::try_from(extent).map_err(|_| self.limit())?,
                )?;
                pending.push(Job::Build(ty, number, n));
                for part in parts.iter().rev() {
                    pending.push(Job::Read(part, number));
                }
            }
            _ => return Err(Self::invalid()),
        }
        Ok(())
    }
    /// The scratch variable a type parameter names in `namespace`.
    fn parameter_variable(
        &mut self,
        id: usize,
        namespace: PrototypeNamespace,
        number: bool,
    ) -> Result<crate::types::Var, crate::admit::RunError> {
        match namespace {
            PrototypeNamespace::Formal(scope) => {
                self.variable(scope, true, id, number)
            }
            PrototypeNamespace::Image(scope) => {
                self.variable(scope, false, id, number)
            }
            PrototypeNamespace::Solved => self.solved_variable(id, number),
        }
    }
    /// A solved parameter is a scratch variable already made, of the same
    /// domain.
    fn solved_variable(
        &self,
        id: usize,
        number: bool,
    ) -> Result<crate::types::Var, crate::admit::RunError> {
        let var =
            crate::types::Var(u32::try_from(id).map_err(|_| Self::invalid())?);
        let mut known = false;
        for &(_, _, _, kind, prior) in &self.variables {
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
        Ok(var)
    }
    /// Record a session the conversion meets, once, in its domain; a
    /// session met again must be in the same domain.
    fn record_session(
        &mut self,
        id: usize,
        number: bool,
    ) -> Result<(), crate::admit::RunError> {
        let mut known = false;
        for &(prior, kind) in &self.sessions {
            self.meter.work(1)?;
            if prior == id {
                if kind != number {
                    return Err(Self::invalid());
                }
                known = true;
                break;
            }
        }
        if !known {
            self.meter.edges(1)?;
            self.sessions.push((id, number));
        }
        Ok(())
    }
    /// Build a scheduled former from the last `n` converted parts.
    fn converted_former(
        &self,
        ty: &Type,
        number: bool,
        n: usize,
        built: &mut crate::types::SourceTypes,
    ) -> Result<crate::types::Type, crate::admit::RunError> {
        use crate::types::{SourceTypes, Type as S};
        self.charge(1, n, u64::try_from(n).map_err(|_| self.limit())?)?;
        let mut parts = SourceTypes(built.0.split_off(built.0.len() - n));
        Ok(match ty {
            Type::Array { .. } | Type::Function { .. } => {
                self.charge(2, 2, 2)?;
                let second = alloc::boxed::Box::new(
                    parts.0.pop().expect("second child"),
                );
                let first =
                    alloc::boxed::Box::new(parts.0.pop().expect("first child"));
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
            Type::Tuple(_) => S::Tuple(core::mem::take(&mut parts.0)),
            Type::Packed(_) => S::Either(core::mem::take(&mut parts.0)),
            Type::Sum(_) if number => S::Sum(core::mem::take(&mut parts.0)),
            Type::Meaning { index, .. } => {
                self.nominal("meaning", Some(*index), &mut parts)?
            }
            Type::All(_) => self.nominal("all", None, &mut parts)?,
            Type::Not(_) => self.nominal("not", None, &mut parts)?,
            Type::Sum(_) => self.nominal("alternatives", None, &mut parts)?,
            _ => unreachable!("scheduled constructor"),
        })
    }
    pub(in crate::admit::machine) fn source_schema(
        &mut self,
        root: &Type,
        scope: usize,
        tables: &hir::Tables,
    ) -> Result<crate::types::SourceTypes, crate::admit::RunError> {
        self.convert(root, PrototypeNamespace::Image(scope), false, tables)
    }
    pub(in crate::admit::machine) fn freeze_sources(
        &mut self,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        prefix: &[usize],
    ) -> Result<ProofStep, crate::admit::RunError> {
        self.charge(2, 0, 1)?;
        let sources = self.image_sources(schemas)?;
        let Some(classes) = self.source_classes(&sources)? else {
            return Ok(ProofStep::Contradiction);
        };
        if !self.freeze_classes(&classes)? {
            return Ok(ProofStep::Contradiction);
        }
        self.group_numbers(&sources, prefix)
    }
    /// The image variables the schemas hold, each once, with the scope of
    /// the image that made it and its domain.
    fn image_sources(
        &self,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
    ) -> Result<alloc::vec::Vec<ImageSource>, crate::admit::RunError> {
        use crate::types::Type as S;
        let mut sources = alloc::vec::Vec::new();
        let mut pending = alloc::vec::Vec::new();
        for (_, _, source) in schemas {
            self.meter.edges(1)?;
            pending.push(&source.0[0]);
            while let Some(part) = pending.pop() {
                self.meter.work(1)?;
                match part {
                    S::Var(var) => self.record_source(*var, &mut sources)?,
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
        Ok(sources)
    }
    /// Record a schema variable once, with its image's scope and domain.
    fn record_source(
        &self,
        var: crate::types::Var,
        sources: &mut alloc::vec::Vec<ImageSource>,
    ) -> Result<(), crate::admit::RunError> {
        for &(_, prior, _) in sources.iter() {
            self.meter.work(1)?;
            if prior == var {
                return Ok(());
            }
        }
        let mut origin = None;
        for &(scope, formal, _, number, prior) in &self.variables {
            self.meter.work(1)?;
            if prior == var && !formal {
                origin = Some((scope, number));
                break;
            }
        }
        let (origin, number) = origin.ok_or_else(Self::invalid)?;
        self.meter.edges(1)?;
        sources.push((origin, var, number));
        Ok(())
    }
    /// The type sources' representatives in the current substitution;
    /// `None` when one is no variable, or two sources of one image share a
    /// representative.
    fn source_classes(
        &self,
        sources: &[ImageSource],
    ) -> Result<Option<alloc::vec::Vec<SourceClass>>, crate::admit::RunError>
    {
        use crate::types::Type as S;
        self.meter.nodes(1)?;
        let mut classes = alloc::vec::Vec::new();
        for &(origin, var, number) in sources {
            self.meter.work(1)?;
            if number {
                continue;
            }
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
            let applied = self
                .subst
                .apply_using(
                    &S::Var(var),
                    &mut crate::hir::sum::TypeWork::bounded(&mut charge),
                )
                .map_err(|_| self.limit())?;
            let S::Var(representative) = &applied.0[0] else {
                return Ok(None);
            };
            for &(prior, _, class) in &classes {
                self.meter.work(1)?;
                if prior == origin && class == *representative {
                    return Ok(None);
                }
            }
            self.meter.edges(1)?;
            classes.push((origin, var, *representative));
        }
        Ok(Some(classes))
    }
    /// Equate each distinct representative with the rigid image of its
    /// first source; false on a contradiction.
    fn freeze_classes(
        &mut self,
        classes: &[SourceClass],
    ) -> Result<bool, crate::admit::RunError> {
        use crate::types::Type as S;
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
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// Original numeric variables can already denote sums. Assign their
    /// identities, leaving the original equations to prove those sums.
    fn group_numbers(
        &mut self,
        sources: &[ImageSource],
        prefix: &[usize],
    ) -> Result<ProofStep, crate::admit::RunError> {
        use crate::types::{Type as S, Var};
        self.meter.nodes(2)?;
        let mut groups: alloc::vec::Vec<Var> = alloc::vec::Vec::new();
        let mut assigned = alloc::vec::Vec::new();
        let mut cursor = 0;
        for &(origin, var, number) in sources {
            self.meter.work(1)?;
            if !number {
                continue;
            }
            let options = self.open_groups(origin, groups.len(), &assigned)?;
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
    /// The groups a numeric source of image `origin` may join: those no
    /// other source of the same image holds.
    fn open_groups(
        &self,
        origin: usize,
        groups: usize,
        assigned: &[(usize, usize)],
    ) -> Result<alloc::vec::Vec<usize>, crate::admit::RunError> {
        self.meter.nodes(1)?;
        let mut options = alloc::vec::Vec::new();
        for group in 0..groups {
            self.meter.work(1)?;
            let mut occupied = false;
            for &(prior, prior_group) in assigned {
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
        Ok(options)
    }
}
