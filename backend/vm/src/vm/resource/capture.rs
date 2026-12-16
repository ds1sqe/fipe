//! Capture a frozen expectation and the resource identities it needs.
use super::{Frozen, Template};
use crate::{
    hir::{self, Type},
    value::{
        current,
        resource::{Descriptor, ResourceType},
        typework::{materialize, Work},
        Prelude, Reason,
    },
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    vec,
    vec::Vec,
};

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
    fn merge(&mut self, other: &Self, work: &Work) -> Result<(), Reason> {
        work.pay(1)?;
        self.resource |= other.resource;
        for p in &other.exposed {
            work.pay(1)?;
            self.exposed.insert(*p);
        }
        for p in &other.demanded {
            work.pay(1)?;
            self.demanded.insert(*p);
        }
        for p in &other.unresolved {
            work.pay(1)?;
            self.unresolved.insert(*p);
        }
        Ok(())
    }
    fn demand(
        &mut self,
        ty: &Type,
        formals: &[usize],
        work: &Work,
    ) -> Result<(), Reason> {
        let mut nodes = vec![ty];
        while let Some(node) = nodes.pop() {
            work.pay(1)?;
            match node {
                Type::Parameter(p) => {
                    work.pay(u64::try_from(formals.len()).unwrap_or(u64::MAX))?;
                    if formals.contains(p) {
                        self.demanded.insert(*p);
                    } else {
                        self.unresolved.insert(Free::Parameter(*p));
                    }
                }
                Type::Session(p) => {
                    self.unresolved.insert(Free::Session(*p));
                }
                _ => current::children(node, &mut nodes, work)?,
            }
        }
        Ok(())
    }
}

fn nominals(
    ty: &Type,
    pending: &mut Vec<usize>,
    work: &Work,
) -> Result<(), Reason> {
    let mut nodes = vec![ty];
    while let Some(node) = nodes.pop() {
        work.pay(1)?;
        if let Type::Meaning { index, .. } = node {
            pending.push(*index);
        }
        current::children(node, &mut nodes, work)?;
    }
    Ok(())
}

fn capture_templates(
    root: &Type,
    tables: &hir::Tables,
    work: &Work,
) -> Result<BTreeMap<usize, Template>, Reason> {
    let mut pending = Vec::new();
    nominals(root, &mut pending, work)?;
    let mut templates = BTreeMap::new();
    while let Some(index) = pending.pop() {
        work.pay(1)?;
        if templates.contains_key(&index) {
            continue;
        }
        let Some(meaning) = tables.meanings.get(index) else {
            return Err(Reason::Host("invalid resource type".into()));
        };
        work.pay(u64::try_from(meaning.parameters.len()).unwrap_or(u64::MAX))?;
        let mut template = Template {
            parameters: meaning.parameters.clone(),
            resource: meaning.resource,
            constructors: Vec::new(),
            stamp: None,
            summary: Summary::default(),
        };
        // Resource payload fields do not describe script-visible values.
        if !meaning.resource {
            for constructor in &meaning.constructors {
                work.pay(1)?;
                let mut fields = Vec::new();
                for field in &constructor.fields {
                    work.pay(1)?;
                    let copied = materialize(
                        &field.ty,
                        &[],
                        &[],
                        tables,
                        work,
                        &mut Ok,
                    )?;
                    nominals(&copied.0[0], &mut pending, work)?;
                    fields.push(copied);
                }
                template.constructors.push(fields);
            }
        }
        templates.insert(index, template);
    }
    Ok(templates)
}

impl Frozen {
    pub fn capture(
        ty: &Type,
        tables: &hir::Tables,
        prelude: Rc<Prelude>,
        work: &Work,
    ) -> Result<Self, Reason> {
        let ordinary = work.independent();
        let work = if work.charges_resources(tables) {
            work
        } else {
            &ordinary
        };
        if !work.charges_resources(tables) {
            return Ok(Self {
                root: materialize(ty, &[], &[], tables, work, &mut Ok)?,
                templates: BTreeMap::new(),
                prelude,
                label: crate::vm::fits::named_with(ty, tables, work)?,
                direct: None,
                ordinary: true,
                exposes_resources: false,
                association: Vec::new(),
                issued: crate::hir::resource_cache::Issued::default(),
            });
        }
        let root = materialize(ty, &[], &[], tables, work, &mut Ok)?;
        let templates = capture_templates(&root.0[0], tables, work)?;
        let label = match &root.0[0] {
            Type::Meaning { index, .. } => tables
                .meanings
                .get(*index)
                .map_or("checked value", |m| m.label.as_str()),
            _ => "checked value",
        };
        work.pay(u64::try_from(label.len()).unwrap_or(u64::MAX))?;
        let mut frozen = Self {
            root,
            templates,
            prelude,
            label: label.into(),
            direct: None,
            ordinary: false,
            exposes_resources: false,
            association: Vec::new(),
            issued: crate::hir::resource_cache::Issued::default(),
        };
        loop {
            let mut changed = false;
            work.pay(
                u64::try_from(frozen.templates.len()).unwrap_or(u64::MAX),
            )?;
            let keys: Vec<_> = frozen.templates.keys().copied().collect();
            for index in keys {
                work.pay(1)?;
                let template = &frozen.templates[&index];
                let mut summary = Summary::default();
                for constructor in &template.constructors {
                    for field in constructor {
                        summary.merge(
                            &frozen.summary(
                                &field.0[0],
                                &template.parameters,
                                work,
                            )?,
                            work,
                        )?;
                    }
                }
                work.pay(
                    u64::try_from(
                        summary.exposed.len()
                            + summary.demanded.len()
                            + summary.unresolved.len()
                            + template.summary.exposed.len()
                            + template.summary.demanded.len()
                            + template.summary.unresolved.len(),
                    )
                    .unwrap_or(u64::MAX),
                )?;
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
        frozen.finish_capture(tables, work)?;
        Ok(frozen)
    }
    fn finish_capture(
        &mut self,
        tables: &hir::Tables,
        work: &Work,
    ) -> Result<(), Reason> {
        let summary = self.summary(&self.root.0[0], &[], work)?;
        if !summary.unresolved.is_empty() {
            return Err(Reason::Host("nonconcrete resource identity".into()));
        }
        self.exposes_resources = summary.resource;
        let required = self.required_stamps(work)?;
        for index in required {
            work.pay(1)?;
            self.templates.get_mut(&index).expect("template").stamp =
                Some(tables.resource_cache.stamp(index));
        }
        if let Type::Meaning { index, .. } = &self.root.0[0] {
            if self.templates[index].resource {
                self.direct = Some(self.witness(&self.root.0[0], work)?);
            }
        }
        let association = {
            work.pay(1)?;
            let mut roots = vec![&self.root.0[0]];
            for template in self.templates.values() {
                work.pay(1)?;
                for constructor in &template.constructors {
                    work.pay(1)?;
                    for field in constructor {
                        work.pay(1)?;
                        roots.push(&field.0[0]);
                    }
                }
            }
            current::capture_bindings(&roots, tables, work)?
        };
        self.association = association;
        // A shared snapshot: later stamps copy the cache, not this capture.
        self.issued = tables.resource_cache.issued();
        Ok(())
    }

    fn summary(
        &self,
        ty: &Type,
        formals: &[usize],
        work: &Work,
    ) -> Result<Summary, Reason> {
        enum Job<'a> {
            Read(&'a Type),
            Join(&'a Type, usize),
        }
        let mut jobs = vec![Job::Read(ty)];
        let mut done: Vec<Summary> = Vec::new();
        while let Some(job) = jobs.pop() {
            work.pay(1)?;
            match job {
                Job::Read(node) => {
                    if let Some(immediate) =
                        self.immediate_summary(node, formals, work)?
                    {
                        done.push(immediate);
                        continue;
                    }
                    let mut parts = Vec::new();
                    match node {
                        Type::Array { element, .. } => {
                            work.pay(1)?;
                            parts.push(element.as_ref());
                        }
                        _ => current::children(node, &mut parts, work)?,
                    }
                    jobs.push(Job::Join(node, parts.len()));
                    jobs.extend(parts.into_iter().rev().map(Job::Read));
                }
                Job::Join(node, count) => {
                    let values = done.split_off(done.len() - count);
                    let result =
                        self.joined_summary(node, &values, formals, work)?;
                    done.push(result);
                }
            }
        }
        Ok(done.pop().expect("summary"))
    }

    fn immediate_summary(
        &self,
        node: &Type,
        formals: &[usize],
        work: &Work,
    ) -> Result<Option<Summary>, Reason> {
        let mut immediate = Summary::default();
        let descend = match node {
            Type::Parameter(p) => {
                work.pay(u64::try_from(formals.len()).unwrap_or(u64::MAX))?;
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
                        immediate.demand(argument, formals, work)?;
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
        node: &Type,
        values: &[Summary],
        formals: &[usize],
        work: &Work,
    ) -> Result<Summary, Reason> {
        let mut result = Summary::default();
        if let Type::Meaning { index, arguments } = node {
            if Some(*index) == self.prelude.vec
                || Some(*index) == self.prelude.deque
            {
                if let Some(element) = values.first() {
                    result.merge(element, work)?;
                }
            } else {
                return self.templates[index]
                    .instantiate_summary(arguments, values, formals, work);
            }
        } else {
            for value in values {
                result.merge(value, work)?;
            }
        }
        Ok(result)
    }

    pub fn direct(
        &self,
    ) -> Result<ResourceType, crate::value::resource::ResourceError> {
        self.direct
            .clone()
            .ok_or(crate::value::resource::ResourceError::NotResourceResult)
    }

    fn required_stamps(&self, work: &Work) -> Result<BTreeSet<usize>, Reason> {
        let mut required = BTreeSet::new();
        let mut expanded = BTreeSet::new();
        let mut nodes = vec![(&self.root.0[0], false)];
        while let Some((node, identity)) = nodes.pop() {
            work.pay(1)?;
            if let Type::Meaning { index, arguments } = node {
                let template = &self.templates[index];
                if identity || template.resource {
                    work.pay(
                        u64::try_from(required.len())
                            .unwrap_or(u64::MAX)
                            .saturating_add(1),
                    )?;
                    required.insert(*index);
                    work.pay(
                        u64::try_from(arguments.len()).unwrap_or(u64::MAX),
                    )?;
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
                        work,
                    )?;
                }
            } else if identity {
                let mut parts = Vec::new();
                current::children(node, &mut parts, work)?;
                nodes.extend(parts.into_iter().map(|part| (part, true)));
            } else {
                match node {
                    Type::Tuple(parts) | Type::Packed(parts) => {
                        work.pay(
                            u64::try_from(parts.len()).unwrap_or(u64::MAX),
                        )?;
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

    pub(super) fn witness(
        &self,
        ty: &Type,
        work: &Work,
    ) -> Result<ResourceType, Reason> {
        // Template indices remain frozen; only stamp identity crosses contexts.
        let mut stamps = Vec::new();
        let root = materialize(
            ty,
            &[],
            &[],
            &hir::Tables::default(),
            work,
            &mut |index| {
                let stamp = self
                    .templates
                    .get(&index)
                    .and_then(|template| template.stamp.as_ref())
                    .ok_or_else(|| {
                        Reason::Defect("nonconcrete resource identity".into())
                    })?;
                for (local, known) in stamps.iter().enumerate() {
                    work.pay(1)?;
                    if Rc::ptr_eq(known, stamp) {
                        return Ok(local);
                    }
                }
                work.pay(1)?;
                stamps.push(Rc::clone(stamp));
                Ok(stamps.len() - 1)
            },
        )?;
        Ok(ResourceType(Rc::new(Descriptor { root, stamps })))
    }
}

impl Template {
    fn instantiate_summary(
        &self,
        arguments: &[Type],
        values: &[Summary],
        formals: &[usize],
        work: &Work,
    ) -> Result<Summary, Reason> {
        let mut result = Summary {
            resource: self.summary.resource,
            ..Summary::default()
        };
        for free in &self.summary.unresolved {
            work.pay(1)?;
            result.unresolved.insert(*free);
        }
        for (position, parameter) in self.parameters.iter().enumerate() {
            work.pay(1)?;
            if self.summary.exposed.contains(parameter) {
                if let Some(value) = values.get(position) {
                    result.merge(value, work)?;
                }
            }
            if self.summary.demanded.contains(parameter) {
                if let Some(argument) = arguments.get(position) {
                    result.demand(argument, formals, work)?;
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
        work: &Work,
    ) -> Result<(), Reason> {
        for (position, parameter) in self.parameters.iter().enumerate() {
            work.pay(1)?;
            if let Some(argument) = arguments.get(position) {
                if self.summary.demanded.contains(parameter) {
                    nodes.push((argument, true));
                }
                if self.summary.exposed.contains(parameter) {
                    nodes.push((argument, false));
                }
            }
        }
        work.pay(
            u64::try_from(expanded.len())
                .unwrap_or(u64::MAX)
                .saturating_add(1),
        )?;
        if expanded.insert(index) {
            for constructor in &self.constructors {
                for field in constructor {
                    work.pay(1)?;
                    nodes.push((&field.0[0], false));
                }
            }
        }
        Ok(())
    }
}
