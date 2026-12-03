//! Source bindings for rename, kept separate from original runtime targets.
use super::{Alias, Binding, Origin, Reference, Resolver, Space, Target};
use crate::{
    ast::{ImportName, Name},
    token::Span,
};
use alloc::vec::Vec;

impl Resolver<'_> {
    fn reference(&mut self, span: Span, binding: &Binding) {
        let reference = Reference {
            span,
            target: binding.target.clone(),
            alias: binding.alias.clone(),
        };
        if self.resolved.references.last() != Some(&reference) {
            self.resolved.references.push(reference);
        }
    }

    fn source_binding(&self, name: &str, space: Space) -> Option<Binding> {
        let target = match space {
            Space::Value => self.lookup_value(name),
            Space::Type => self.lookup_type(name),
        }?;
        let shadowed = space == Space::Value
            && self
                .scopes
                .iter()
                .rev()
                .any(|scope| scope.iter().any(|(local, _)| local == name));
        let alias = if shadowed {
            None
        } else {
            self.defined(name, space)
                .and_then(|defined| defined.alias.clone())
        };
        Some(Binding { target, alias })
    }

    pub(super) fn reference_name(&mut self, name: &Name, space: Space) {
        if name.segments[0] == "Self"
            || (name.segments.len() == 1
                && space == Space::Type
                && self.parameters.contains(&name.segments[0]))
        {
            return;
        }
        let mut start = name.span.start;
        let parts: Vec<_> = name
            .segments
            .iter()
            .map(|segment| {
                let span = Span {
                    start,
                    end: start + segment.len(),
                };
                start = span.end + 1;
                span
            })
            .collect();
        self.reference_path(&name.segments, &parts, space, false);
    }

    pub(super) fn reference_import(&mut self, name: &ImportName, space: Space) {
        self.reference_path(&name.segments, &name.parts, space, true);
    }

    fn reference_path(
        &mut self,
        segments: &[alloc::string::String],
        parts: &[Span],
        space: Space,
        import: bool,
    ) {
        let first = &segments[0];
        let relative = import && first == "self";
        let consumed = if relative { 2 } else { 1 };
        let binding = if import {
            let root = segments[..consumed.min(segments.len())].join(".");
            let Some(selected) = self.import_origin(&root) else {
                return;
            };
            self.source_binding(first, Space::Value)
                .filter(|binding| {
                    binding.target == Target::Module(selected.clone())
                })
                .or_else(|| Some(Binding::direct(Target::Module(selected))))
        } else {
            let head_space = if segments.len() > 1 {
                if first.starts_with(char::is_uppercase) {
                    Space::Type
                } else {
                    Space::Value
                }
            } else {
                space
            };
            self.source_binding(first, head_space)
                .or_else(|| {
                    (space == Space::Type)
                        .then(|| self.source_binding(first, Space::Value))
                        .flatten()
                })
                .or_else(|| {
                    self.module_origin(first)
                        .map(|origin| Binding::direct(Target::Module(origin)))
                })
        };
        let Some(mut binding) = binding else { return };
        if let Some(span) = parts.get(consumed - 1) {
            self.reference(*span, &binding);
        }
        for (index, segment) in segments.iter().enumerate().skip(consumed) {
            let Target::Module(origin) = &binding.target else {
                break;
            };
            let member_space = if index + 1 == segments.len() {
                space
            } else {
                Space::Value
            };
            let Some(found) = self
                .exported_binding(origin, segment, member_space)
                .or_else(|| {
                    self.exported_binding(origin, segment, Space::Value)
                })
            else {
                break;
            };
            binding = found;
            self.reference(parts[index], &binding);
        }
    }

    pub(super) fn define_import(
        &mut self,
        path: &ImportName,
        name: &Name,
        space: Space,
        target: Target,
        public: bool,
    ) {
        let alias = path.alias.as_ref().map_or_else(
            || {
                self.resolved
                    .references
                    .iter()
                    .rev()
                    .find(|reference| {
                        Some(&reference.span) == path.parts.last()
                            && reference.target == target
                    })
                    .and_then(|reference| reference.alias.clone())
            },
            |alias| {
                Some(Alias {
                    origin: Origin::This,
                    site: alias.span,
                })
            },
        );
        self.define(name, space, target.clone(), public);
        let Some(index) =
            self.frame_index[space as usize].get(path.local()).copied()
        else {
            return;
        };
        let defined = &mut self.frame[index];
        if defined.site != name.span || defined.target != target {
            return;
        }
        defined.alias.clone_from(&alias);
        if path.alias.is_some() {
            self.reference(name.span, &Binding { target, alias });
        }
    }
}
