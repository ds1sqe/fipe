//! Frozen expectation capture copied from `backend/vm/src/vm/resource/capture.rs`.
use super::{
    capture_bindings, children, copy, defect, units, Frozen, Template,
};
use crate::ops::{calls, dispatch::Types, fail, pay, Ctx, Faulted};
use fipe_hir::hir::{self, Type};
use fipe_value::value::Reason;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Free {
    Parameter(usize),
    Session(usize),
}

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Summary {
    resource: bool,
    exposed: BTreeSet<usize>,
    demanded: BTreeSet<usize>,
    unresolved: BTreeSet<Free>,
}

impl Summary {
    fn merge(&mut self, other: &Self, node: usize) -> Result<(), Faulted> {
        pay(1, node)?;
        self.resource |= other.resource;
        for p in &other.exposed {
            pay(1, node)?;
            self.exposed.insert(*p);
        }
        for p in &other.demanded {
            pay(1, node)?;
            self.demanded.insert(*p);
        }
        for p in &other.unresolved {
            pay(1, node)?;
            self.unresolved.insert(*p);
        }
        Ok(())
    }

    fn demand(
        &mut self,
        ty: &Type,
        formals: &[usize],
        node: usize,
    ) -> Result<(), Faulted> {
        let mut nodes = vec![ty];
        while let Some(next) = nodes.pop() {
            pay(1, node)?;
            match next {
                Type::Parameter(p) => {
                    pay(units(formals.len()), node)?;
                    if formals.contains(p) {
                        self.demanded.insert(*p);
                    } else {
                        self.unresolved.insert(Free::Parameter(*p));
                    }
                }
                Type::Session(p) => {
                    self.unresolved.insert(Free::Session(*p));
                }
                _ => children(next, &mut nodes, node)?,
            }
        }
        Ok(())
    }

    fn len(&self) -> usize {
        self.exposed.len() + self.demanded.len() + self.unresolved.len()
    }
}

fn nominals(
    ty: &Type,
    pending: &mut Vec<usize>,
    node: usize,
) -> Result<(), Faulted> {
    let mut nodes = vec![ty];
    while let Some(next) = nodes.pop() {
        pay(1, node)?;
        if let Type::Meaning { index, .. } = next {
            pending.push(*index);
        }
        children(next, &mut nodes, node)?;
    }
    Ok(())
}

fn capture_templates(
    root: &Type,
    tables: &hir::Tables,
    node: usize,
) -> Result<BTreeMap<usize, Template>, Faulted> {
    let mut pending = Vec::new();
    nominals(root, &mut pending, node)?;
    let mut templates = BTreeMap::new();
    while let Some(index) = pending.pop() {
        pay(1, node)?;
        if templates.contains_key(&index) {
            continue;
        }
        let Some(meaning) = tables.meanings.get(index) else {
            return Err(defect(node, "invalid resource type"));
        };
        pay(units(meaning.parameters.len()), node)?;
        let mut template = Template {
            parameters: meaning.parameters.clone(),
            resource: meaning.resource,
            constructors: Vec::new(),
            stamped: false,
            summary: Summary::default(),
        };
        if !meaning.resource {
            for constructor in &meaning.constructors {
                pay(1, node)?;
                let mut fields = Vec::new();
                for field in &constructor.fields {
                    pay(1, node)?;
                    let copied = copy(tables, &field.ty, &[], &[], node)?;
                    nominals(&copied, &mut pending, node)?;
                    fields.push(Types(vec![copied]));
                }
                template.constructors.push(fields);
            }
        }
        templates.insert(index, template);
    }
    Ok(templates)
}

impl Frozen {
    /// `Frozen::capture` when the run charges resources.
    pub(in crate::ops) fn capture(
        ctx: &Ctx,
        ty: &Type,
        node: usize,
    ) -> Result<Self, Faulted> {
        let tables = ctx.tables();
        let root = Types(vec![copy(&tables, ty, &[], &[], node)?]);
        let templates = capture_templates(&root.0[0], &tables, node)?;
        let label = match &root.0[0] {
            Type::Meaning { index, .. } => tables
                .meanings
                .get(*index)
                .map_or("checked value", |m| m.label.as_str()),
            _ => "checked value",
        };
        pay(units(label.len()), node)?;
        let mut frozen = Self {
            label: label.into(),
            root,
            templates,
            prelude: std::rc::Rc::clone(&ctx.prelude),
            direct: false,
            association: Vec::new(),
        };
        loop {
            let mut changed = false;
            pay(units(frozen.templates.len()), node)?;
            let keys: Vec<_> = frozen.templates.keys().copied().collect();
            for index in keys {
                pay(1, node)?;
                let template = &frozen.templates[&index];
                let mut summary = Summary::default();
                for constructor in &template.constructors {
                    for field in constructor {
                        let part = frozen.summary(
                            &field.0[0],
                            &template.parameters,
                            node,
                        )?;
                        summary.merge(&part, node)?;
                    }
                }
                pay(units(summary.len() + template.summary.len()), node)?;
                if summary != template.summary {
                    frozen
                        .templates
                        .get_mut(&index)
                        .expect("template")
                        .summary = summary;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        frozen.finish_capture(&tables, node)?;
        Ok(frozen)
    }

    fn finish_capture(
        &mut self,
        tables: &hir::Tables,
        node: usize,
    ) -> Result<(), Faulted> {
        let summary = self.summary(&self.root.0[0], &[], node)?;
        if !summary.unresolved.is_empty() {
            return Err(fail(
                node,
                Reason::Host("nonconcrete resource identity".into()),
            ));
        }
        for index in self.required_stamps(node)? {
            pay(1, node)?;
            self.templates.get_mut(&index).expect("template").stamped = true;
        }
        if let Type::Meaning { index, .. } = &self.root.0[0] {
            if self.templates[index].resource {
                self.witness(&self.root.0[0], node)?;
                self.direct = true;
            }
        }
        pay(1, node)?;
        let mut roots = vec![&self.root.0[0]];
        for template in self.templates.values() {
            pay(1, node)?;
            for constructor in &template.constructors {
                pay(1, node)?;
                for field in constructor {
                    pay(1, node)?;
                    roots.push(&field.0[0]);
                }
            }
        }
        self.association = capture_bindings(&roots, tables, node)?;
        Ok(())
    }

    fn summary(
        &self,
        ty: &Type,
        formals: &[usize],
        node: usize,
    ) -> Result<Summary, Faulted> {
        enum Job<'a> {
            Read(&'a Type),
            Join(&'a Type, usize),
        }
        let mut jobs = vec![Job::Read(ty)];
        let mut done: Vec<Summary> = Vec::new();
        while let Some(job) = jobs.pop() {
            pay(1, node)?;
            match job {
                Job::Read(next) => {
                    if let Some(immediate) =
                        self.immediate_summary(next, formals, node)?
                    {
                        done.push(immediate);
                        continue;
                    }
                    let mut parts = Vec::new();
                    match next {
                        Type::Array { element, .. } => {
                            pay(1, node)?;
                            parts.push(element.as_ref());
                        }
                        _ => children(next, &mut parts, node)?,
                    }
                    jobs.push(Job::Join(next, parts.len()));
                    jobs.extend(parts.into_iter().rev().map(Job::Read));
                }
                Job::Join(next, count) => {
                    let values = done.split_off(done.len() - count);
                    let joined =
                        self.joined_summary(next, &values, formals, node)?;
                    done.push(joined);
                }
            }
        }
        Ok(done.pop().expect("summary"))
    }

    fn immediate_summary(
        &self,
        next: &Type,
        formals: &[usize],
        node: usize,
    ) -> Result<Option<Summary>, Faulted> {
        let mut immediate = Summary::default();
        let descend = match next {
            Type::Parameter(p) => {
                pay(units(formals.len()), node)?;
                if formals.contains(p) {
                    immediate.exposed.insert(*p);
                }
                false
            }
            Type::Meaning { index, arguments } => {
                let template = &self.templates[index];
                if template.resource {
                    immediate.resource = true;
                    for argument in arguments {
                        immediate.demand(argument, formals, node)?;
                    }
                    false
                } else if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque
                {
                    true
                } else {
                    !template.constructors.is_empty()
                }
            }
            Type::Tuple(_) | Type::Packed(_) => true,
            Type::Array { length, .. } => !matches!(
                length.as_ref(),
                Type::Number(n) if n.to_u64() == Some(0)
            ),
            _ => false,
        };
        Ok((!descend).then_some(immediate))
    }

    fn joined_summary(
        &self,
        next: &Type,
        values: &[Summary],
        formals: &[usize],
        node: usize,
    ) -> Result<Summary, Faulted> {
        let mut result = Summary::default();
        if let Type::Meaning { index, arguments } = next {
            if Some(*index) == self.prelude.vec
                || Some(*index) == self.prelude.deque
            {
                if let Some(element) = values.first() {
                    result.merge(element, node)?;
                }
            } else {
                return self.templates[index]
                    .instantiate_summary(arguments, values, formals, node);
            }
        } else {
            for value in values {
                result.merge(value, node)?;
            }
        }
        Ok(result)
    }

    fn required_stamps(&self, node: usize) -> Result<BTreeSet<usize>, Faulted> {
        let mut required = BTreeSet::new();
        let mut expanded = BTreeSet::new();
        let mut nodes = vec![(&self.root.0[0], false)];
        while let Some((next, identity)) = nodes.pop() {
            pay(1, node)?;
            if let Type::Meaning { index, arguments } = next {
                let template = &self.templates[index];
                if identity || template.resource {
                    pay(units(required.len()).saturating_add(1), node)?;
                    required.insert(*index);
                    pay(units(arguments.len()), node)?;
                    nodes.extend(arguments.iter().map(|arg| (arg, true)));
                } else if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque
                {
                    if let Some(element) = arguments.first() {
                        nodes.push((element, false));
                    }
                } else if !template.constructors.is_empty() {
                    template.expand_stamps(
                        *index,
                        arguments,
                        &mut expanded,
                        &mut nodes,
                        node,
                    )?;
                }
            } else if identity {
                let mut parts = Vec::new();
                children(next, &mut parts, node)?;
                nodes.extend(parts.into_iter().map(|part| (part, true)));
            } else {
                match next {
                    Type::Tuple(parts) | Type::Packed(parts) => {
                        pay(units(parts.len()), node)?;
                        nodes.extend(parts.iter().map(|part| (part, false)));
                    }
                    Type::Array { element, length }
                        if !matches!(length.as_ref(),
                            Type::Number(n) if n.to_u64() == Some(0)) =>
                    {
                        nodes.push((element, false));
                    }
                    _ => {}
                }
            }
        }
        Ok(required)
    }

    /// The price of `witness`: the type copied over empty tables, each
    /// stamped meaning found among those met so far.
    pub(super) fn witness(
        &self,
        ty: &Type,
        node: usize,
    ) -> Result<(), Faulted> {
        let empty = hir::Tables::default();
        let mut stamps: Vec<usize> = Vec::new();
        calls::type_mode(
            (&empty, &mut |index| {
                if !self.templates.get(&index).is_some_and(|t| t.stamped) {
                    return Err(defect(node, "nonconcrete resource identity"));
                }
                for (local, known) in stamps.iter().enumerate() {
                    pay(1, node)?;
                    if *known == index {
                        return Ok(local);
                    }
                }
                pay(1, node)?;
                stamps.push(index);
                Ok(stamps.len() - 1)
            }),
            ty,
            &[],
            (true, true),
            node,
        )
        .map(drop)
    }
}

impl Template {
    fn instantiate_summary(
        &self,
        arguments: &[Type],
        values: &[Summary],
        formals: &[usize],
        node: usize,
    ) -> Result<Summary, Faulted> {
        let mut result = Summary {
            resource: self.summary.resource,
            ..Summary::default()
        };
        for free in &self.summary.unresolved {
            pay(1, node)?;
            result.unresolved.insert(*free);
        }
        for (position, parameter) in self.parameters.iter().enumerate() {
            pay(1, node)?;
            if self.summary.exposed.contains(parameter) {
                if let Some(value) = values.get(position) {
                    result.merge(value, node)?;
                }
            }
            if self.summary.demanded.contains(parameter) {
                if let Some(argument) = arguments.get(position) {
                    result.demand(argument, formals, node)?;
                }
            }
        }
        Ok(result)
    }

    fn expand_stamps<'a>(
        &'a self,
        index: usize,
        arguments: &'a [Type],
        expanded: &mut BTreeSet<usize>,
        nodes: &mut Vec<(&'a Type, bool)>,
        node: usize,
    ) -> Result<(), Faulted> {
        for (position, parameter) in self.parameters.iter().enumerate() {
            pay(1, node)?;
            if let Some(argument) = arguments.get(position) {
                if self.summary.demanded.contains(parameter) {
                    nodes.push((argument, true));
                }
                if self.summary.exposed.contains(parameter) {
                    nodes.push((argument, false));
                }
            }
        }
        pay(units(expanded.len()).saturating_add(1), node)?;
        if expanded.insert(index) {
            for constructor in &self.constructors {
                for field in constructor {
                    pay(1, node)?;
                    nodes.push((&field.0[0], false));
                }
            }
        }
        Ok(())
    }
}
