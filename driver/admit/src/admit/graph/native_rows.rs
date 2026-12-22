//! The written rows a native call enters: rows its structural walk selects, its
//! member and sum rows, and Sort's `cmp` comparisons.
use super::super::machine;
use super::data_only::primitive_type;
use super::source_run::SourceWork;
use super::{invalid, ArgumentSource, CallResult, Trace, ValueSource};
use crate::hir::owned::Forest;
use crate::hir::{self, Type};
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::{typework, Value};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// Whether `ty` is a meaning without constructors outside the prelude: a
/// Host value whose tag, whatever the Host built, decides what a walk over
/// it meets, not this type.
fn host_opaque(program: &crate::mir::Program, ty: &hir::Type) -> bool {
    let hir::Type::Meaning { index, .. } = ty else {
        return false;
    };
    let tables = program.tables.borrow();
    tables.meanings.get(*index).is_some_and(|meaning| {
        meaning.constructors.is_empty()
            && Some(meaning.namespace) != tables.prelude_namespace
    })
}

/// Whether `ty` is a prelude member limit used as a type (`Show`, `Eq`): its
/// values are packed, so a walk selects a row by the tag of the value inside.
fn packed_limit(
    program: &crate::mir::Program,
    ty: &hir::Type,
    prelude: &crate::value::Prelude,
) -> bool {
    let hir::Type::Meaning { index, .. } = ty else {
        return false;
    };
    let tables = program.tables.borrow();
    ![prelude.vec, prelude.deque].contains(&Some(*index))
        && tables.meanings.get(*index).is_some_and(|meaning| {
            meaning.constructors.is_empty()
                && Some(meaning.namespace) == tables.prelude_namespace
        })
}

impl<'a> Trace<'a> {
    /// The members walked at a position of a packed type while the program
    /// has a written or host row of them. Any such row may run there, also
    /// one below the value inside, and the trace enters none of them: the
    /// proof covers their Host calls by [`machine::row_calls`].
    pub(in super::super) fn packed(&self) -> &[&'static str] {
        &self.packed
    }

    /// Note a walk of `labels` at `ty` when `ty` is packed.
    fn packed_walk(
        &mut self,
        program: &crate::mir::Program,
        labels: &[&'static str],
        ty: &hir::Type,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        if packed_limit(program, ty, &self.prelude) {
            for label in labels {
                meter.work(1)?;
                if !self.packed.contains(label) {
                    meter.edges(1)?;
                    self.packed.push(label);
                }
            }
        }
        Ok(())
    }

    /// The value sources of sort keys, and whether every key is modeled.
    fn key_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        keys: Vec<CallResult>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        let mut complete = true;
        let mut sources = Vec::new();
        for key in keys {
            meter.work(1)?;
            match key {
                CallResult::Body(target) => {
                    let (returned, ready) = self
                        .return_sources(program, references, target, meter)?;
                    complete &= ready && !returned.is_empty();
                    meter.edges(returned.len())?;
                    sources.extend(returned);
                }
                CallResult::View(view) => {
                    meter.edges(1)?;
                    sources.push(ValueSource::View(view));
                }
                _ => complete = false,
            }
        }
        Ok((sources, complete))
    }
    /// `Walk::cmp` orders each pair of actual keys through the written `cmp`
    /// row of the receiver key, as `member_invoke` calls it: enter that row's
    /// body with the receiver key at its spot and every key as the other.
    /// A key without a written root row is walked structurally, and every
    /// written row reachable below it is entered the same way with the keys'
    /// projected fields; a reachable row the graph cannot place leaves the
    /// Sort incomplete.
    pub(super) fn sort_comparisons(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        invocation: &crate::vm::shape::InvocationShape,
        keys: Vec<CallResult>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use machine::WalkedComparison;
        let (sources, mut complete) =
            self.key_sources(program, references, keys, meter)?;
        let mut targets = Vec::new();
        let mut structural = false;
        for receiver in sources.clone() {
            meter.work(1)?;
            let value = match receiver {
                ValueSource::Value(value) => Some(value),
                _ => None,
            };
            match machine::walked_comparison(
                program,
                self.shapes,
                invocation.result(),
                value,
                &self.prelude,
                meter,
            )? {
                WalkedComparison::Structural => structural = true,
                WalkedComparison::Unmodeled => complete = false,
                WalkedComparison::Definition(body, meanings, spot) => {
                    if let Some(target) = self.enter_comparison(
                        receiver,
                        &sources,
                        body,
                        Rc::new(meanings),
                        spot,
                        meter,
                    )? {
                        targets.push(target);
                    } else {
                        complete = false;
                    }
                }
            }
        }
        if !structural {
            return Ok((targets, complete));
        }
        let Some(nested) = machine::nested_comparisons(
            program,
            self.shapes,
            invocation.result(),
            &self.prelude,
            meter,
        )?
        else {
            return Ok((targets, false));
        };
        for row in nested {
            meter.work(1)?;
            let meanings = Rc::new(row.meanings);
            let mut fields = Vec::new();
            for source in &sources {
                meter.nodes(1)?;
                let projected = self.source_work(
                    program,
                    references,
                    SourceWork::Emit {
                        source: *source,
                        fields: row.fields.clone(),
                        goal: 0,
                    },
                    meter,
                )?;
                complete &= projected.complete && !projected.values.is_empty();
                for value in projected.values {
                    meter.work(
                        u64::try_from(fields.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if !fields.contains(&value) {
                        meter.edges(1)?;
                        fields.push(value);
                    }
                }
            }
            for receiver in fields.clone() {
                meter.work(1)?;
                if let Some(target) = self.enter_comparison(
                    receiver,
                    &fields,
                    row.body,
                    Rc::clone(&meanings),
                    row.spot,
                    meter,
                )? {
                    targets.push(target);
                } else {
                    complete = false;
                }
            }
        }
        Ok((targets, complete))
    }

    /// Enter a written `cmp` row's body for one receiver, paired with every
    /// operand of the same position. `None` when the pair is unmodeled.
    fn enter_comparison(
        &mut self,
        receiver: ValueSource<'a>,
        operands: &[ValueSource<'a>],
        body: usize,
        meanings: Rc<Forest>,
        spot: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        // The keys share the concrete key type, so every operand fits the
        // receiver's row as its paired operand unless it arrives packed.
        if operands.iter().any(|source| {
            matches!(source, ValueSource::Value(Value::Packed(_)))
        }) {
            return Ok(None);
        }
        meter.nodes(1)?;
        meter.edges(operands.len() + 1)?;
        let mut arguments = alloc::vec![
            Some(ArgumentSource::Sources(operands.to_vec())),
            Some(ArgumentSource::Sources(operands.to_vec())),
        ];
        arguments[spot] = Some(ArgumentSource::Sources(alloc::vec![receiver]));
        let target = self.insert(body, meanings, None, arguments, meter)?;
        meter.edges(1)?;
        Ok(Some(target))
    }

    /// Whether a native can reach no written row the graph does not enter.
    /// Its member use comes from `native_members`, which classifies every
    /// prelude native: one that walks its operands must meet no written row
    /// of those members at any position of an operand type; `read` must
    /// meet none on its target; one the graph does not model is incomplete.
    pub(super) fn native_walk_rows(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use machine::{NativeMembers, WalkedMember};
        let owner = &self.calls[call];
        let site = owner.site;
        let shape = Rc::clone(&owner.shape);
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Native(declaration),
            ..
        } = program.bodies[site.0].blocks[site.1].terminator
        else {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        };
        let parameters = shape.parameters();
        match machine::native_members(
            program,
            declaration,
            &shape,
            meter,
        )? {
            // The sort callback models its key comparisons (`sort_comparisons`).
            NativeMembers::None | NativeMembers::Sort => Ok((Vec::new(), true)),
            NativeMembers::Unmodeled => Ok((Vec::new(), false)),
            NativeMembers::Walk(["add", "zero"]) => {
                self.sum_rows(program, live, site, &shape, meter)
            }
            NativeMembers::Walk(labels) => {
                self.walk_rows(program, live, labels, parameters, meter)
            }
            // A sequence or text extent is read without a member.
            NativeMembers::Member(WalkedMember::Len)
                if parameters.first().is_some_and(|ty| {
                    matches!(ty, hir::Type::Array { .. })
                        || matches!(ty, hir::Type::Meaning { index, .. }
                            if [self.prelude.vec, self.prelude.string].contains(&Some(*index)))
                }) =>
            {
                Ok((Vec::new(), true))
            }
            NativeMembers::Member(member) => {
                self.member_row(program, live, member, &shape, meter)
            }
            // `written_read` selects the target's row by its type and
            // calls it with the text, a primitive needing no source.
            NativeMembers::Read(target) => {
                use machine::{WalkedComparison, WalkedMember};
                let hir::Type::Meaning { index, .. } = target else {
                    return Ok((Vec::new(), false));
                };
                let Some(written) =
                    Self::written_receivers(program, &["read"], meter)?
                else {
                    return Ok((Vec::new(), false));
                };
                if !written.contains(&index) {
                    return Ok((Vec::new(), true));
                }
                if !machine::concrete_type(shape.result(), meter)? {
                    return Ok((Vec::new(), false));
                }
                match machine::walked_row(
                    program,
                    self.shapes,
                    (WalkedMember::Read, shape.result()),
                    &target,
                    None,
                    &self.prelude,
                    meter,
                )? {
                    WalkedComparison::Structural => Ok((Vec::new(), true)),
                    WalkedComparison::Unmodeled => Ok((Vec::new(), false)),
                    WalkedComparison::Definition(body, meanings, _) => {
                        let entered = self.enter_row(
                            program, live, body, meanings, meter,
                        )?;
                        Ok(entered.map_or_else(
                            || (Vec::new(), false),
                            |target| (alloc::vec![target], true),
                        ))
                    }
                }
            }
        }
    }

    /// The one row `len` or `concat` calls on its receiver (`member_call`
    /// in immediate.rs), selected by the receiver's type as the value's
    /// tag selects it: a meaning without arguments, every argument
    /// data-only. Any other receiver type falls back to
    /// [`Self::walk_modeled`].
    fn member_row(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        member: machine::WalkedMember,
        shape: &crate::vm::shape::InvocationShape,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use machine::WalkedComparison;
        let labels = member.labels();
        let parameters = shape.parameters();
        let Some(written) = Self::written_receivers(program, labels, meter)?
        else {
            return Ok((Vec::new(), false));
        };
        let receiver = parameters.get(member.arity() - 1).filter(|ty| {
            matches!(ty, hir::Type::Meaning { index, arguments }
                if arguments.is_empty() && written.contains(index))
        });
        let Some(receiver) = receiver else {
            return Ok((
                Vec::new(),
                self.walk_modeled(program, labels, parameters, meter)?,
            ));
        };
        if !machine::concrete_type(shape.result(), meter)? {
            return Ok((Vec::new(), false));
        }
        // The row is entered with no argument sources.
        for ty in parameters {
            if !self.data_only(program, ty, meter)? {
                return Ok((Vec::new(), false));
            }
        }
        match machine::walked_row(
            program,
            self.shapes,
            (member, shape.result()),
            receiver,
            None,
            &self.prelude,
            meter,
        )? {
            WalkedComparison::Structural => Ok((Vec::new(), true)),
            WalkedComparison::Unmodeled => Ok((Vec::new(), false)),
            WalkedComparison::Definition(body, meanings, _) => {
                let entered =
                    self.enter_row(program, live, body, meanings, meter)?;
                Ok(entered.map_or_else(
                    || (Vec::new(), false),
                    |target| (alloc::vec![target], true),
                ))
            }
        }
    }

    /// Both possible sum routes are entered. Data-only accumulators keep no
    /// callable provenance, including when an add result becomes the receiver.
    fn sum_rows(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        site: (usize, usize),
        shape: &crate::vm::shape::InvocationShape,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use machine::{DefaultTarget, WalkedComparison, WalkedMember};
        let result = shape.result();
        let Some(written) =
            Self::written_receivers(program, &["add", "zero"], meter)?
        else {
            return Ok((Vec::new(), false));
        };
        if !matches!(result, hir::Type::Meaning { index, .. } if written.contains(index))
        {
            return Ok((
                Vec::new(),
                self.walk_modeled(
                    program,
                    &["add", "zero"],
                    shape.parameters(),
                    meter,
                )?,
            ));
        }
        if !matches!(result, hir::Type::Meaning { arguments, .. } if arguments.is_empty())
            || !self.data_only(program, result, meter)?
            || machine::opaque_meaning(program, result)
            || !Self::prelude_arguments(program, shape.parameters(), meter)?
        {
            return Ok((Vec::new(), false));
        }
        let WalkedComparison::Definition(body, meanings, _) =
            machine::walked_row(
                program,
                self.shapes,
                (WalkedMember::Add, result),
                result,
                None,
                &self.prelude,
                meter,
            )?
        else {
            return Ok((Vec::new(), false));
        };
        let Some(add) = self.enter_row(program, live, body, meanings, meter)?
        else {
            return Ok((Vec::new(), false));
        };
        let zero = machine::sum_zero_target(
            program,
            self.shapes,
            site,
            result,
            &self.prelude,
            meter,
            self.prepared,
        )?;
        let Some(
            DefaultTarget::Definition { body, meanings, .. }
            | DefaultTarget::Global {
                context: Some((body, meanings)),
                ..
            },
        ) = zero
        else {
            return Ok((alloc::vec![add], false));
        };
        // Local entries need the initializer's value provenance, not just its type.
        for block in &program.bodies[body].blocks {
            meter.work(1)?;
            for statement in &block.statements {
                meter.work(1)?;
                if matches!(statement, crate::mir::Statement::Enter { .. }) {
                    return Ok((alloc::vec![add], false));
                }
            }
        }
        let Some(zero) =
            self.enter_row(program, live, body, meanings, meter)?
        else {
            return Ok((alloc::vec![add], false));
        };
        meter.nodes(1)?;
        meter.edges(2)?;
        Ok((alloc::vec![add, zero], true))
    }

    /// The context of a written row's function `body` a native calls,
    /// with no argument sources: its data-only parameters read as `Data`.
    /// `None` for a row that admits its input by a contract, whose guards
    /// the graph does not attach here. Ordinary runs require an entered
    /// caller; retained prepares also collect unentered rows as evidence for
    /// the frozen environment and the check against the destination's offers.
    pub(super) fn enter_row(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        body: usize,
        meanings: Forest,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        meter.work(1)?;
        if (!live
            && !self
                .prepared
                .is_some_and(machine::PreparedProgram::retained))
            || program
                .receiver_contexts
                .get(body)
                .and_then(Option::as_ref)
                .is_some_and(|context| context.input_contract.is_some())
        {
            return Ok(None);
        }
        meter.nodes(1)?;
        let target =
            self.insert(body, Rc::new(meanings), None, Vec::new(), meter)?;
        meter.edges(1)?;
        Ok(Some(target))
    }

    /// The meanings with a written or host row of the `labels` members;
    /// `None` when such a row's receiver is not a meaning, as it may match
    /// any type. Prelude-native and derived rows are not written.
    fn written_receivers(
        program: &crate::mir::Program,
        labels: &[&str],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<Vec<usize>>, RunError> {
        let tables = program.tables.borrow();
        let mut written = Vec::new();
        for member in &tables.dispatch {
            meter.work(1)?;
            if !labels.contains(&member.label.as_str()) {
                continue;
            }
            for row in &member.rows {
                meter.work(1)?;
                let prelude_native = matches!(row.target, hir::Implementation::Declared(index)
                    if tables.declarations.get(index).is_some_and(|declared|
                        Some(declared.namespace) == tables.prelude_namespace));
                if prelude_native
                    || matches!(row.target, hir::Implementation::Derived { .. })
                {
                    continue;
                }
                match row.receiver {
                    hir::Type::Meaning { index, .. } => {
                        meter.edges(1)?;
                        written.push(index);
                    }
                    _ => return Ok(None),
                }
            }
        }
        Ok(Some(written))
    }

    /// Whether a structural walk over values of the `parameters` types can
    /// select no written row of the `labels` members at any position: no
    /// position is a written receiver or a [`host_opaque`] type. A packed
    /// position is noted ([`Self::packed`]).
    fn walk_modeled(
        &mut self,
        program: &crate::mir::Program,
        labels: &[&'static str],
        parameters: &[hir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        // ponytail: a fixed visit cap stands in for a finite-shape proof of
        // non-uniform recursive types; past it the native stays incomplete.
        const VISITS: usize = 64;
        let Some(written) = Self::written_receivers(program, labels, meter)?
        else {
            return Ok(false);
        };
        let mut seen: Vec<hir::Type> = Vec::new();
        let mut pending = Vec::new();
        for ty in parameters {
            pending.append(&mut typework::copy_type(ty, meter)?.0);
        }
        while let Some(ty) = pending.pop() {
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if primitive_type(&ty, &self.prelude)
                || matches!(ty, hir::Type::Number(_))
                || seen.contains(&ty)
            {
                continue;
            }
            if seen.len() == VISITS {
                return Ok(false);
            }
            meter.nodes(1)?;
            seen.push(ty.clone());
            if matches!(&ty, hir::Type::Meaning { index, .. }
                if written.contains(index))
                || host_opaque(program, &ty)
            {
                return Ok(false);
            }
            if !written.is_empty() {
                self.packed_walk(program, labels, &ty, meter)?;
            }
            if !self.queue_positions(program, &ty, &mut pending, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Queue the positions a structural walk meets directly below `ty`: the
    /// parts of a tuple, the element of an array, the argument of a `Vec` or
    /// `Deque` and the fields of every constructor of a meaning. `false` for
    /// any other type, where the walk cannot follow.
    fn queue_positions(
        &self,
        program: &crate::mir::Program,
        ty: &hir::Type,
        pending: &mut Vec<hir::Type>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let tables = program.tables.borrow();
        let mut push = |ty: &Type, parameters: &[usize], arguments: &[Type]| {
            let mut ty = typework::project_type(
                ty, parameters, arguments, &tables, meter,
            )?;
            pending.append(&mut ty.0);
            Ok::<_, RunError>(())
        };
        match ty {
            hir::Type::Tuple(parts) => {
                for part in parts {
                    push(part, &[], &[])?;
                }
            }
            hir::Type::Array { element, .. } => push(element, &[], &[])?,
            hir::Type::Meaning { index, arguments } => {
                let meaning =
                    tables.meanings.get(*index).ok_or_else(invalid)?;
                if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque
                {
                    for argument in arguments {
                        push(argument, &[], &[])?;
                    }
                }
                for constructor in &meaning.constructors {
                    for field in &constructor.fields {
                        push(&field.ty, &meaning.parameters, arguments)?;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The written rows a structural `eq`, `cmp` or `show` walk (`walk.rs`)
    /// over values of the `parameters` types can enter, and whether every
    /// one is modelled. The walk selects a row by a value's tag; the tag of a
    /// data-only value of a meaning without arguments is its static type, so
    /// each row is selected by the type at its position and its body entered
    /// with no argument sources, where a data-only parameter reads as
    /// `Data`. Positions below a written row are walked too, an
    /// over-approximation. At a packed position the tag is the value's own,
    /// so the walk is noted instead ([`Self::packed`]). Any other member falls
    /// back to [`Self::walk_modeled`]. A [`host_opaque`] position, a host row, a
    /// row at a generic instance or at a type that is not data-only, and a
    /// row that is not a plain function or that admits its input by a
    /// contract stay unmodelled.
    pub(super) fn walk_rows(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        labels: &[&'static str],
        parameters: &[hir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use machine::WalkedMember;
        // ponytail: the same visit cap as `walk_modeled`.
        const VISITS: usize = 64;
        let member = match labels {
            [label] => WalkedMember::of(label),
            _ => None,
        };
        let Some(member) = member else {
            return Ok((
                Vec::new(),
                self.walk_modeled(program, labels, parameters, meter)?,
            ));
        };
        let Some(written) = Self::written_receivers(program, labels, meter)?
        else {
            return Ok((Vec::new(), false));
        };
        let result = member.result(&self.prelude).ok_or_else(invalid)?;
        let mut targets = Vec::new();
        let mut seen: Vec<hir::Type> = Vec::new();
        let mut pending = Vec::new();
        for ty in parameters {
            pending.append(&mut typework::copy_type(ty, meter)?.0);
        }
        while let Some(ty) = pending.pop() {
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if primitive_type(&ty, &self.prelude)
                || matches!(ty, hir::Type::Number(_))
                || seen.contains(&ty)
            {
                continue;
            }
            if seen.len() == VISITS {
                return Ok((targets, false));
            }
            meter.nodes(1)?;
            seen.push(ty.clone());
            if host_opaque(program, &ty) {
                return Ok((targets, false));
            }
            if !written.is_empty() {
                self.packed_walk(program, labels, &ty, meter)?;
            }
            if let hir::Type::Meaning { index, .. } = &ty {
                if written.contains(index)
                    && !self.enter_walked_row(
                        program,
                        live,
                        (member, &result),
                        &ty,
                        &mut targets,
                        meter,
                    )?
                {
                    return Ok((targets, false));
                }
            }
            if !self.queue_positions(program, &ty, &mut pending, meter)? {
                return Ok((targets, false));
            }
        }
        Ok((targets, true))
    }

    /// Enter the written row a structural walk selects at the meaning `ty`,
    /// pushing its context onto `targets`. `false` where the graph cannot
    /// model the row: `ty` has arguments, the row is unmodelled, `ty` is not
    /// data-only, or its body cannot be entered.
    fn enter_walked_row(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        (member, result): (machine::WalkedMember, &hir::Type),
        ty: &hir::Type,
        targets: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use machine::WalkedComparison;
        // Without a static type the walk selects by the tag alone, which
        // names an instance only when it has no arguments.
        if matches!(ty, hir::Type::Meaning { arguments, .. }
            if !arguments.is_empty())
        {
            return Ok(false);
        }
        match machine::walked_row(
            program,
            self.shapes,
            (member, result),
            ty,
            None,
            &self.prelude,
            meter,
        )? {
            WalkedComparison::Structural => (),
            WalkedComparison::Unmodeled => return Ok(false),
            WalkedComparison::Definition(body, meanings, _) => {
                if !self.data_only(program, ty, meter)? {
                    return Ok(false);
                }
                let Some(target) =
                    self.enter_row(program, live, body, meanings, meter)?
                else {
                    return Ok(false);
                };
                targets.push(target);
            }
        }
        Ok(true)
    }
}
