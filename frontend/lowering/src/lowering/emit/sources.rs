//! The sources a line emits from: the line, its files in dependency order,
//! declared constructors and expressions, and recorded instances.
use super::super::{lines, owner, Index, Origin, Rc, Source, String, Vec};

pub(super) fn sources<'a>(
    module: &'a crate::ast::Module,
    resolved: crate::resolve::Resolved,
    typed: crate::typed::Typed,
    declarations: &'a crate::decl::Declarations,
    files: &'a [(String, crate::ast::Module)],
    cache: &crate::typed::files::FileCache,
    modules: &alloc::collections::BTreeMap<Origin, Rc<crate::ast::Module>>,
) -> Option<Vec<Source<'a>>> {
    let mut sources = alloc::vec![Source {
        initializes_file: false,
        declarations,
        files,
        module: Rc::new(module.clone()),
        resolved: Rc::new(resolved),
        typed: Rc::new(typed),
        home: Origin::This,
        parameters_home: Origin::This,
        type_home: Origin::This,
        roots: lines(module),
    }];
    let mut ordered =
        file_order(&sources[0].resolved, declarations, cache.sources(files));
    for (stem, checked) in cache.files.borrow().iter() {
        for dependency in
            file_order(&checked.resolved, declarations, cache.sources(files))
                .into_iter()
                .chain(core::iter::once(stem.clone()))
        {
            if !ordered.contains(&dependency) {
                ordered.push(dependency);
            }
        }
    }
    for stem in ordered {
        let Some(checked) = cache.files.borrow().get(&stem).cloned() else {
            continue;
        };
        let module = &files
            .iter()
            .find(|(name, _)| *name == stem)
            .expect("checked file")
            .1;
        sources.push(Source {
            initializes_file: true,
            declarations,
            files,
            module: Rc::new(module.clone()),
            resolved: checked.resolved.clone(),
            typed: checked.typed,
            home: Origin::File(stem.clone()),
            parameters_home: Origin::File(stem.clone()),
            type_home: Origin::File(stem.clone()),
            roots: lines(module),
        });
    }
    let mut cursor = 0;
    while cursor < sources.len() {
        let constructors = sources[cursor].typed.constructors.clone();
        constructor_sources(
            &mut sources,
            declarations,
            files,
            constructors,
            modules,
        )?;
        let expressions = sources[cursor].typed.declared.clone();
        for expression in expressions {
            // Written defaults are instantiated by their owning call.
            if expression.origin == Origin::This {
                continue;
            }
            if sources[cursor]
                .typed
                .default_instances
                .values()
                .any(|default| {
                    default.origin == expression.origin
                        && default.value == expression.value
                })
            {
                continue;
            }
            if sources.iter().any(|source| {
                source.home == expression.origin
                    && source.roots.contains(&expression.value)
            }) {
                continue;
            }
            let module =
                source_owner(declarations, files, modules, &expression.origin)?;
            sources.push(Source {
                initializes_file: false,
                declarations,
                files,
                module,
                resolved: expression.resolved,
                typed: Rc::clone(&expression.typed),
                parameters_home: expression.origin.clone(),
                type_home: expression.origin.clone(),
                home: expression.origin,
                roots: alloc::vec![expression.value],
            });
        }
        cursor += 1;
    }
    Some(sources)
}

fn constructor_sources<'a>(
    sources: &mut Vec<Source<'a>>,
    declarations: &'a crate::decl::Declarations,
    files: &'a [(String, crate::ast::Module)],
    constructors: Vec<crate::typed::DeclaredConstructor>,
    modules: &alloc::collections::BTreeMap<Origin, Rc<crate::ast::Module>>,
) -> Option<()> {
    for constructor in constructors {
        if sources.iter().any(|source| {
            source.home == constructor.home && source.roots == constructor.roots
        }) {
            continue;
        }
        let module =
            source_owner(declarations, files, modules, &constructor.home)?;
        sources.push(Source {
            initializes_file: false,
            declarations,
            files,
            module,
            resolved: constructor.resolved,
            typed: Rc::clone(&constructor.typed),
            parameters_home: constructor.home.clone(),
            type_home: constructor.home.clone(),
            home: constructor.home,
            roots: constructor.roots,
        });
    }
    Some(())
}

fn source_owner(
    declarations: &crate::decl::Declarations,
    files: &[(String, crate::ast::Module)],
    modules: &alloc::collections::BTreeMap<Origin, Rc<crate::ast::Module>>,
    origin: &Origin,
) -> Option<Rc<crate::ast::Module>> {
    if let Some(module) = modules.get(origin) {
        return Some(module.clone());
    }
    if matches!(origin, Origin::Line(_)) {
        return None;
    }
    Some(Rc::new(owner(declarations, files, origin).clone()))
}

#[must_use]
pub fn file_order(
    resolved: &crate::resolve::Resolved,
    declarations: &crate::decl::Declarations,
    sources: crate::resolve::sources::SourceContext<'_>,
) -> Vec<String> {
    fn visit(
        stem: String,
        declarations: &crate::decl::Declarations,
        sources: crate::resolve::sources::SourceContext<'_>,
        seen: &mut Vec<String>,
        ordered: &mut Vec<String>,
    ) {
        let files = sources.files;
        if seen.contains(&stem) {
            return;
        }
        let Some((_, module)) = files.iter().find(|(name, _)| name == &stem)
        else {
            return;
        };
        seen.push(stem.clone());
        let dependencies = crate::resolve::imported_modules_sources(
            module,
            declarations,
            sources,
            Some(&stem),
            None,
        )
        .into_iter()
        .filter_map(|(root, _)| {
            if root.starts_with("self.")
                || declarations.get_module(&root).is_none()
            {
                crate::resolve::module_key(Some(&stem), &root)
            } else {
                None
            }
        });
        for key in dependencies {
            visit(key, declarations, sources, seen, ordered);
        }
        ordered.push(stem);
    }
    let mut ordered = Vec::new();
    let mut seen = Vec::new();
    for import in &resolved.imports {
        if let Origin::File(stem) = &import.root {
            visit(stem.clone(), declarations, sources, &mut seen, &mut ordered);
        }
    }
    ordered
}

impl Index {
    pub(super) fn recorded_source<'a>(
        &self,
        source: &Source<'a>,
        recorded: &crate::typed::DeclaredExpression,
    ) -> Option<Source<'a>> {
        let home = super::super::home_origin(&source.home, &recorded.origin);
        let module = if recorded.origin == Origin::This {
            source.module.clone()
        } else {
            source_owner(
                source.declarations,
                source.files,
                self.store.source_modules(),
                &home,
            )?
        };
        Some(Source {
            initializes_file: false,
            declarations: source.declarations,
            files: source.files,
            module,
            resolved: recorded.resolved.clone(),
            typed: Rc::clone(&recorded.typed),
            home,
            parameters_home: source.parameters_home.clone(),
            type_home: source.instance_type_home(&recorded.origin),
            roots: alloc::vec![recorded.value],
        })
    }
}
