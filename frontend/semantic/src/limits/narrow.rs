use super::{
    exact, has_limits, meet_path, vec, Entry, ExprKind, ItemKind, Limit,
    Module, Origin, Pass, PatternKind, Site, Span, String, Target, ToString,
    Type, TypeId, TypeKind, TypeName, Vec,
};
use crate::limits::meanings::meaning;
use crate::typed::known::{self, Integer, Known};
impl Pass<'_> {
    /// A local read at `read` meets each range it is narrowed to there.
    fn local(&self, site: Span, read: Option<Span>) -> Known {
        let site = (site.start, site.end);
        let mut known = self
            .locals
            .get(&site)
            .or_else(|| self.frame.and_then(|f| f.facts.get(&site)))
            .cloned()
            .unwrap_or_default();
        self.narrow_local_fact(site, read, &mut known);
        known
    }

    pub(super) fn narrow_local_fact(
        &self,
        site: Site,
        read: Option<Span>,
        known: &mut Known,
    ) {
        // ponytail: linear scan; index by site if a long file slows.
        for narrowed in read.iter().flat_map(|read| {
            self.narrowed.iter().filter(move |n| {
                n.site == site
                    && n.span.start <= read.start
                    && read.end <= n.span.end
            })
        }) {
            let path = if narrowed.len {
                vec![String::from("len")]
            } else {
                Vec::new()
            };
            meet_path(known, path, &narrowed.range);
        }
    }
    /// What is known of a target, read at `read`: a local meets each
    /// range it is narrowed to where the read is.
    pub(super) fn target(
        &self,
        target: Option<&Target>,
        read: Option<Span>,
    ) -> Known {
        match target {
            Some(Target::Local { site }) => self.local(*site, read),
            Some(Target::Value { origin, name })
                if matches!(
                    origin,
                    Origin::Host(_) | Origin::Commands | Origin::Prelude
                ) =>
            {
                let mut known = if *origin == Origin::Prelude {
                    Known::default()
                } else {
                    self.host_fact(origin, name)
                };
                if let Some(function) = self.declared_function(origin, name) {
                    known.function = Some(alloc::boxed::Box::new(function));
                }
                known
            }
            Some(Target::Value {
                origin: Origin::File(stem),
                name,
            }) => {
                let Some((_, module)) =
                    self.files.iter().find(|(n, _)| n == stem)
                else {
                    return Known::default();
                };
                let cache = self.cache.files.borrow();
                let Some(checked) = cache.get(stem) else {
                    return Known::default();
                };
                if !checked.resolve_errors.is_empty()
                    || !checked.type_errors.is_empty()
                {
                    return Known {
                        failure: Some(known::Failure::Dependency),
                        ..Known::default()
                    };
                }
                let mut fact = module
                    .entries
                    .iter()
                    .rev()
                    .find_map(|entry| {
                        let Entry::Line(id) = entry else {
                            return None;
                        };
                        let ExprKind::Bind { pattern, .. } =
                            module.expressions[id.0].kind
                        else {
                            return None;
                        };
                        let PatternKind::Name(n) =
                            &module.patterns[pattern.0].kind
                        else {
                            return None;
                        };
                        if n.segments.last() != Some(name) {
                            return None;
                        }
                        checked
                            .typed
                            .facts
                            .iter()
                            .find(|(site, _)| {
                                *site == (n.span.start, n.span.end)
                            })
                            .map(|(_, known)| known.clone())
                    })
                    .unwrap_or_default();
                fact.rehome(&Origin::File(stem.clone()));
                fact
            }
            Some(Target::Members { head, members }) => {
                let mut fact = self.target(Some(head), read);
                for member in members {
                    fact = fact.part(member);
                }
                fact
            }
            Some(Target::Constructor {
                origin: Origin::Prelude,
                name,
                ..
            }) if name == "True" || name == "False" => Known {
                boolean: Some(name == "True"),
                ..Known::default()
            },
            Some(Target::Constructor { name, .. }) => Known {
                constructor: Some(name.clone()),
                ..Known::default()
            },
            _ => Known::default(),
        }
    }
    pub(super) fn place_facts(&self, ty: &Type, known: &mut Known) {
        if let Type::Named { name, .. } = meaning(ty) {
            known.meaning = Some(name.clone());
        }
        if let Type::Tuple(parts) = ty {
            for (i, ty) in parts.iter().enumerate() {
                let label = i.to_string();
                let index = known
                    .parts
                    .iter()
                    .position(|(n, _)| *n == label)
                    .unwrap_or_else(|| {
                        known.parts.push((label, Known::default()));
                        known.parts.len() - 1
                    });
                self.place_facts(ty, &mut known.parts[index].1);
            }
        }
        if let Type::Array { length, .. } = ty {
            if let Some(n) = length.number() {
                known.parts.retain(|(name, _)| name != "len");
                known.parts.push((
                    String::from("len"),
                    exact(Integer {
                        negative: false,
                        magnitude: n.clone(),
                    }),
                ));
            }
        }
        if let Type::Limited { name, .. } = ty {
            self.limit_facts(name, known);
        }
        // A function place is known by its parameter and result limits
        // (07-checks §What is known 2, 8).
        if let Type::Function { .. } = ty {
            if known.function.is_none() && has_limits(ty) {
                let mut parameters = Vec::new();
                let mut ty = ty;
                while let Type::Function { parameter, result } = ty {
                    parameters.push(
                        has_limits(parameter).then(|| (**parameter).clone()),
                    );
                    ty = result;
                }
                let mut result = Known::default();
                self.place_facts(ty, &mut result);
                known.function =
                    Some(alloc::boxed::Box::new(known::Function {
                        result,
                        ..known::Function::of(parameters)
                    }));
            }
        }
    }
    pub(super) fn limit_facts(&self, ty: &Type, known: &mut Known) {
        match ty {
            Type::Limited { name, .. } => self.limit_facts(name, known),
            Type::Named { name, .. } => {
                self.named_facts(name, known, &mut Vec::new());
            }
            Type::Both(parts) => {
                for part in parts {
                    self.limit_facts(part, known);
                }
            }
            _ => (),
        }
    }
    pub(super) fn named_facts(
        &self,
        name: &TypeName,
        known: &mut Known,
        visited: &mut Vec<TypeName>,
    ) {
        if visited.contains(name) {
            return;
        }
        visited.push(name.clone());
        if let Some((module, base, limits)) = self.declaration(name) {
            let has_test = limits.iter().any(|l| matches!(l, Limit::Test(_)));
            let has_members = self.declarations_by_name().get(name).is_some_and(|i| matches!(&module.entries[*i], Entry::Item(item) if matches!(item.kind, ItemKind::Type { members: Some(_), .. })));
            if !has_test
                && (has_members
                    || limits.iter().any(|l| matches!(l, Limit::Member { .. })))
            {
                return;
            }

            if let Some(base) = base {
                self.base_facts(module, &name.origin, base, known, visited);
            }
            for limit in limits {
                if let Limit::Test(id) = limit {
                    self.narrow_test(module, &name.origin, *id, known);
                }
            }
        }
        if self.declaration(name).is_some_and(|(_, _, limits)| {
            limits.iter().any(|limit| matches!(limit, Limit::Test(_)))
        }) && !known.names.contains(name)
        {
            known.names.push(name.clone());
        }
    }
    fn base_facts(
        &self,
        module: &Module,
        origin: &Origin,
        id: TypeId,
        known: &mut Known,
        visited: &mut Vec<TypeName>,
    ) {
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => {
                for p in parts {
                    self.base_facts(module, origin, *p, known, visited);
                }
            }
            TypeKind::Named { .. } => {
                if let Some(name) = self.type_name(module, origin, id) {
                    if name.origin == Origin::Prelude
                        && matches!(
                            name.name.as_str(),
                            "Integer" | "F32" | "F64"
                        )
                    {
                        known.meaning = Some(name.clone());
                    }
                    if self.declaration(&name).is_some_and(
                        |(_, base, limits)| {
                            base.is_some() || !limits.is_empty()
                        },
                    ) && !matches!(name.name.as_str(), "Bits" | "Size")
                    {
                        self.named_facts(&name, known, visited);
                    }
                }
            }
            _ => (),
        }
    }
}
