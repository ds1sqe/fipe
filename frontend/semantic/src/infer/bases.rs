//! Bases that the check does not expand. The walks of a base read it once
//! for each way to a name, so one that reaches itself does not end, and
//! one that names a type twice doubles at each such type.
use super::{lower::Scope, Infer};
use crate::{
    ast::{
        Entry, ItemKind, Limit, Module, Name, TypeId, TypeKind, TypeParameter,
    },
    resolve::{Origin, Resolved, Target},
    types::TypeName,
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};

/// The most names that one base may have, written out.
const MAX_BASE: u64 = 16_384;
/// The most names that all bases of one check may have, written out.
const MAX_BASES: u64 = 262_144;

const CYCLIC: &str = "has a cyclic base";
const LARGE: &str =
    "has a base too large: written out, it has more than 16384 names";
const LARGE_TOGETHER: &str = "has a base too large for this check: written \
     out, all its bases together have more than 262144 names";

/// A type whose base is not to be expanded.
pub(super) struct Refused {
    pub name: Name,
    pub problem: &'static str,
    /// Whether to say so: one message tells that a limit is passed.
    pub told: bool,
}

/// What a check leaves out of its module and the files it uses.
#[derive(Default)]
pub(super) struct Cut {
    /// The module and the files without the refused bases, if any.
    pub module: Option<Module>,
    pub files: Option<Vec<(String, Module)>>,
    /// The refused types of the module.
    pub here: Vec<Refused>,
    /// The used files' types with which a limit is passed, as `file.Type`,
    /// and the problem. A file's own check names its cycles, but the limit
    /// is the using check's.
    pub past: Vec<(String, &'static str)>,
}

/// Whether a module declares a type over a base.
pub(super) fn based(module: &Module) -> bool {
    types(module).next().is_some()
}

impl Infer<'_> {
    /// The refused bases of this module and of the files it uses. The
    /// files come first, and count once.
    pub(super) fn cut(&self) -> Cut {
        let (module, files) = (self.module, self.files);
        // A file's own check has the file among `files` too.
        let own = self.visiting.last().cloned();
        let mut counter = Counter::default();
        let mut cut = Cut::default();
        for (index, (stem, file)) in files.iter().enumerate() {
            if Some(stem) == own.as_ref() {
                continue;
            }
            let origin = Origin::File(stem.clone());
            let refused = self.refused(file, &origin, &mut counter);
            if refused.is_empty() {
                continue;
            }
            let stripped = cut.files.get_or_insert_with(|| files.to_vec());
            stripped[index].1 = without(file, &refused);
            cut.past.extend(
                refused
                    .iter()
                    .filter(|r| r.told && r.problem != CYCLIC)
                    .map(|r| {
                        let name = super::last(&r.name);
                        (alloc::format!("{stem}.{name}"), r.problem)
                    }),
            );
        }
        cut.here = self.refused(module, &Origin::This, &mut counter);
        if !cut.here.is_empty() {
            cut.module = Some(without(module, &cut.here));
        }
        cut
    }

    /// The types of `module`, known as `origin`, whose base reaches a
    /// cycle, or with which the written-out names pass a limit.
    pub(super) fn refused(
        &self,
        module: &Module,
        origin: &Origin,
        counter: &mut Counter,
    ) -> Vec<Refused> {
        let mut found = Vec::new();
        for (name, _) in types(module) {
            let node = TypeName {
                origin: origin.clone(),
                name: super::last(name),
            };
            self.write_out(&node, counter);
            let Some(written) = counter.written.get(&node) else {
                continue;
            };
            let size = written.size();
            let (problem, told) = if written.cyclic {
                (CYCLIC, true)
            } else if size > MAX_BASE {
                // Said where the limit is passed, not at each type above.
                (LARGE, !written.over_large)
            } else if counter.total.saturating_add(size) > MAX_BASES {
                (LARGE_TOGETHER, !core::mem::replace(&mut counter.told, true))
            } else {
                counter.total += size;
                continue;
            };
            found.push(Refused {
                name: name.clone(),
                problem,
                told,
            });
        }
        found
    }

    /// Count `root`'s base and the types it reaches. No walk of the stack:
    /// a chain of types can be long.
    fn write_out(&self, root: &TypeName, counter: &mut Counter) {
        let mut pending = alloc::vec![root.clone()];
        // The types begun and not counted: each is above the next.
        let mut above = BTreeSet::new();
        while let Some(node) = pending.last().cloned() {
            if counter.written.contains_key(&node) {
                pending.pop();
                continue;
            }
            above.insert(node.clone());
            let mut missing = Vec::new();
            let mut written = self.base_names(&node, counter, &mut missing);
            let before = pending.len();
            for name in missing {
                if above.contains(&name) {
                    written.cyclic = true;
                } else {
                    pending.push(name);
                }
            }
            // An argument counts once the type it is given to is counted,
            // so a base is read again until nothing is missing.
            if pending.len() == before {
                pending.pop();
                above.remove(&node);
                counter.written.insert(node, written);
            }
        }
    }

    /// The names in the base of `node`. A type it reaches that is not
    /// counted yet goes to `missing`.
    fn base_names(
        &self,
        node: &TypeName,
        counter: &Counter,
        missing: &mut Vec<TypeName>,
    ) -> Written {
        let mut written = Written::default();
        let (Some(module), Some(scope)) =
            (self.owner(&node.origin), self.scope(&node.origin))
        else {
            return written;
        };
        let cached = match &node.origin {
            Origin::File(stem) => self.cached_file(stem),
            _ => None,
        };
        let resolved = match &scope {
            Scope::This => Some(self.resolved),
            Scope::Line { resolved, .. } => Some(*resolved),
            Scope::Declared { .. } => {
                cached.as_ref().map(|checked| &*checked.resolved)
            }
        };
        for entry in self.type_entries(module, &node.name) {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Type {
                parameters,
                base: Some(base),
                ..
            } = &item.kind
            else {
                continue;
            };
            let place = Place {
                module,
                resolved,
                node,
                parameters,
            };
            let names = self.part_names(&place, *base, counter, missing);
            written.add(&names, 1);
        }
        written
    }

    /// The names that `part`, written at `place`, is made of: those of its
    /// types, and of the arguments that stand in them.
    fn part_names(
        &self,
        place: &Place<'_>,
        part: TypeId,
        counter: &Counter,
        missing: &mut Vec<TypeName>,
    ) -> Written {
        let mut written = Written::default();
        for (id, name, arguments) in heads(place.module, part) {
            let found = match self.base_target(place, id, name) {
                Some(Target::Type { origin, name }) => TypeName {
                    origin: if origin == Origin::This {
                        place.node.origin.clone()
                    } else {
                        origin
                    },
                    name,
                },
                Some(Target::SelfType) => place.node.clone(),
                Some(Target::Variable(name)) => {
                    let parameter = place
                        .parameters
                        .iter()
                        .position(|p| super::last(&p.name) == name);
                    match parameter {
                        Some(index) => written.parameter(index, 1),
                        None => written.name(1),
                    }
                    continue;
                }
                _ => {
                    written.name(1);
                    continue;
                }
            };
            written.name(1);
            let Some(below) = counter.written.get(&found) else {
                missing.push(found);
                continue;
            };
            written.name(below.names);
            written.cyclic |= below.cyclic;
            written.over_large |= below.size() > MAX_BASE;
            for (index, times) in below.parameters.iter().enumerate() {
                match arguments.get(index) {
                    _ if *times == 0 => (),
                    Some(argument) => {
                        let names =
                            self.part_names(place, *argument, counter, missing);
                        written.add(&names, *times);
                    }
                    None => written.name(*times),
                }
            }
        }
        written
    }

    /// What a name in a base stands for, looked up as the expansion of the
    /// base does.
    fn base_target(
        &self,
        place: &Place<'_>,
        id: TypeId,
        name: &Name,
    ) -> Option<Target> {
        if let Some(resolved) = place.resolved {
            return resolved.ty(id).cloned();
        }
        if name.segments == ["Self"] {
            return Some(Target::SelfType);
        }
        self.declared_names.target(
            place.module,
            &place.node.origin,
            name,
            self.declarations,
            self.file_cache.sources(self.files),
        )
    }
}

/// Where a base is written.
struct Place<'m> {
    module: &'m Module,
    /// The targets of the module's names, where the resolver has them.
    resolved: Option<&'m Resolved>,
    node: &'m TypeName,
    parameters: &'m [TypeParameter],
}

/// The names of a base when written out.
#[derive(Default)]
struct Written {
    /// Without the type's own parameters.
    names: u64,
    /// How often each parameter of the type stands in it.
    parameters: Vec<u64>,
    /// Whether it reaches a cycle.
    cyclic: bool,
    /// Whether it names a type whose base is too large.
    over_large: bool,
}

impl Written {
    const fn name(&mut self, times: u64) {
        self.names = self.names.saturating_add(times);
    }

    fn parameter(&mut self, index: usize, times: u64) {
        if self.parameters.len() <= index {
            self.parameters.resize(index + 1, 0);
        }
        self.parameters[index] = self.parameters[index].saturating_add(times);
    }

    fn add(&mut self, part: &Self, times: u64) {
        self.name(part.names.saturating_mul(times));
        for (index, count) in part.parameters.iter().enumerate() {
            self.parameter(index, count.saturating_mul(times));
        }
        self.cyclic |= part.cyclic;
        self.over_large |= part.over_large;
    }

    fn size(&self) -> u64 {
        self.parameters
            .iter()
            .fold(self.names, |size, count| size.saturating_add(*count))
    }
}

/// The count over the types of one check.
#[derive(Default)]
pub(super) struct Counter {
    written: BTreeMap<TypeName, Written>,
    total: u64,
    told: bool,
}

fn types(module: &Module) -> impl Iterator<Item = (&Name, TypeId)> {
    module.entries.iter().filter_map(|entry| match entry {
        Entry::Item(item) => match &item.kind {
            ItemKind::Type {
                name,
                base: Some(base),
                ..
            } => Some((name, *base)),
            _ => None,
        },
        Entry::Line(_) => None,
    })
}

/// The names a base is made of, with the arguments given to each.
fn heads(module: &Module, base: TypeId) -> Vec<(TypeId, &Name, &[TypeId])> {
    let mut names = Vec::new();
    let mut parts = alloc::vec![base];
    while let Some(part) = parts.pop() {
        match &module.types[part.0].kind {
            TypeKind::Both(types) | TypeKind::Either(types) => {
                parts.extend(types);
            }
            TypeKind::Not(inner) => parts.push(*inner),
            TypeKind::Named { name, arguments } => {
                names.push((part, name, arguments.as_slice()));
            }
            _ => (),
        }
    }
    names
}

/// `module` with the bases of `refused` not there, so the check can go on.
/// Their tests go too: a test needs a base.
fn without(module: &Module, refused: &[Refused]) -> Module {
    let mut module = module.clone();
    for entry in &mut module.entries {
        let Entry::Item(item) = entry else { continue };
        if let ItemKind::Type {
            name, base, limits, ..
        } = &mut item.kind
        {
            if refused.iter().any(|r| r.name.segments == name.segments) {
                *base = None;
                limits.retain(|limit| !matches!(limit, Limit::Test(_)));
            }
        }
    }
    module
}
