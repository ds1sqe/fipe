//! File checking is shared by every use in one compilation unit.
use super::Infer;
use crate::{
    ast::Module,
    decl::Declarations,
    resolve,
    typed::{
        binding::Local,
        files::{CheckedFile, FileCache},
    },
};
use alloc::{rc::Rc, string::String, vec::Vec};

pub fn check_file(
    stem: &str,
    declarations: &Declarations,
    files: &[(String, Module)],
    cache: &FileCache,
    visiting: &[String],
) -> Option<CheckedFile> {
    if let Some(checked) = cache.files.borrow().get(stem) {
        return Some(checked.clone());
    }
    let (_, module) = files.iter().find(|(name, _)| name == stem)?;
    let (resolved, resolve_errors) = resolve::resolve_used_sources(
        module,
        declarations,
        cache.sources(files),
        stem,
    );
    let mut visiting = visiting.to_vec();
    visiting.push(String::from(stem));
    let (typed, type_errors) = super::run(
        module,
        &resolved,
        declarations,
        files,
        None,
        (&visiting, cache),
        usize::MAX,
    );
    let checked = CheckedFile {
        resolved: Rc::new(resolved),
        typed: Rc::new(typed),
        resolve_errors,
        type_errors,
    };
    cache
        .files
        .borrow_mut()
        .insert(String::from(stem), checked.clone());
    Some(checked)
}

impl Infer<'_> {
    pub(super) fn cached_file(&self, stem: &str) -> Option<CheckedFile> {
        self.file_cache.files.borrow().get(stem).cloned()
    }

    /// A file checked in this unit, or checked now; none inside its
    /// own import cycle.
    pub(super) fn checked_file(&self, stem: &str) -> Option<CheckedFile> {
        if self.visiting.iter().any(|s| s == stem) {
            return None;
        }
        check_file(
            stem,
            self.declarations,
            self.files,
            self.file_cache,
            &self.visiting,
        )
    }

    /// A checked file's top-level bindings as locals, by site, for an
    /// expression of the file typed on its own.
    pub(super) fn file_locals(
        &self,
        stem: &str,
    ) -> Vec<((usize, usize), Local)> {
        let Some((checked, (_, module))) = self
            .checked_file(stem)
            .zip(self.files.iter().find(|(name, _)| name == stem))
        else {
            return Vec::new();
        };
        module
            .entries
            .iter()
            .filter_map(|entry| {
                let crate::ast::Entry::Line(id) = entry else {
                    return None;
                };
                let crate::ast::ExprKind::Bind { pattern, value, .. } =
                    &module.expressions[id.0].kind
                else {
                    return None;
                };
                let crate::ast::PatternKind::Name(name) =
                    &module.patterns[pattern.0].kind
                else {
                    return None;
                };
                let scheme = checked.typed.binding(*id)?.clone();
                let heads = match &module.expressions[value.0].kind {
                    crate::ast::ExprKind::Arms(arms) => {
                        Some(super::arms::heads_in(module, arms))
                    }
                    _ => None,
                };
                Some((
                    (name.span.start, name.span.end),
                    Local {
                        scheme,
                        heads,
                        owner: None,
                    },
                ))
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "files_documentation_tests.rs"]
mod documentation_tests;

#[cfg(test)]
#[path = "files_prepared_cache_tests.rs"]
mod prepared_cache_tests;
