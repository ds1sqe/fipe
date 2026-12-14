//! Sources from the checked files and the supplied homes they reference.
use super::{cards::cards, exports::declared_exports, hex, Source};
use fipe_ast::ast::Module;
use fipe_base::token::Span;
use fipe_host::SourceProfile;
use fipe_host_runner::File;
use fipe_library::library::Prepared;
use fipe_semantic::{
    decl::{self, Declarations},
    infer,
    resolve::{self, Origin, Target},
};
use std::collections::BTreeSet;

pub(super) fn file_source(
    file: &File,
    module: &Module,
    entry: bool,
    declarations: &Declarations,
    modules: &[(String, Module)],
) -> Result<Source, (u8, String)> {
    let (resolved, errors) = resolve::resolve_partial_at(
        module,
        declarations,
        modules,
        Some(file.stem()),
    );
    if !errors.is_empty() {
        return Err((
            1,
            format!("{}: resolution failed: {errors:?}", file.path().display()),
        ));
    }
    let (typed, _) =
        infer::infer_partial(module, &resolved, declarations, modules);
    let mut source = Source {
        home: Origin::File(file.stem().into()),
        label: format!("File {}", file.stem()),
        page: if entry {
            "index.md".into()
        } else {
            format!("file-{}.md", hex(file.stem()))
        },
        text: file.text().into(),
        module: module.clone(),
        resolved,
        typed: typed.documentation,
        cards: Vec::new(),
    };
    source.cards = cards(&source, &source.resolved.exports);
    Ok(source)
}

pub(super) fn referenced_homes(source: &Source) -> BTreeSet<Origin> {
    let blocks = source.module.logical_documentation_blocks();
    let selected = |span: Span| {
        blocks.iter().any(|block| {
            (block.owner.is_none()
                || source.cards.iter().any(|card| card.owner == block.owner))
                && block.text.text_offset(span.start).is_some()
                && block.text.text_offset(span.end).is_some()
        })
    };
    let mut homes = BTreeSet::new();
    for link in source
        .resolved
        .documentation_links
        .iter()
        .filter(|link| selected(link.span))
    {
        if let Some(target) = &link.target {
            target_homes(target, &mut homes);
        }
    }
    for card in &source.cards {
        if let Some(target) = &card.alias {
            target_homes(target, &mut homes);
        }
    }
    for link in source.typed.iter().filter(|link| selected(link.span)) {
        for member in &link.members {
            if let Some((home, _)) = &member.destination {
                homes.insert(home.clone());
            }
        }
    }
    homes
}

pub(super) fn supplied(
    profile: SourceProfile,
    declarations: &Declarations,
    prepared: Option<&Prepared>,
    modules: &[(String, Module)],
    home: Origin,
) -> Option<Source> {
    let (namespace, text, page) = match &home {
        Origin::Prelude => (
            &declarations.prelude,
            decl::prelude_source(),
            "prelude.md".into(),
        ),
        Origin::Commands => (
            declarations.commands.as_ref()?,
            supplied_text(profile, "commands")?,
            "commands.md".into(),
        ),
        Origin::Host(name) => (
            declarations.get_module(name)?,
            supplied_text(profile, name)?,
            format!("host-{}.md", hex(name)),
        ),
        Origin::File(name) => {
            return library_source(prepared?, declarations, modules, name)
        }
        _ => return None,
    };
    let (resolved, _) = resolve::resolve_declared_source(
        &namespace.module,
        declarations,
        &home,
    );
    let exports = declared_exports(namespace, &home);
    let mut source = Source {
        label: format!("Supplied {home:?}"),
        page,
        text: text.into(),
        module: namespace.module.clone(),
        typed: infer::infer_declared_documentation(declarations, &home),
        home,
        resolved,
        cards: Vec::new(),
    };
    source.cards = cards(&source, &exports);
    Some(source)
}

/// The page of a prepared library source, resolved with its own
/// bindings, as checking saw it.
fn library_source(
    prepared: &Prepared,
    declarations: &Declarations,
    modules: &[(String, Module)],
    name: &str,
) -> Option<Source> {
    let (_, text) = prepared.sources().find(|(stem, _)| *stem == name)?;
    let (resolved, _) = resolve::resolve_prepared_file(prepared, name)?;
    let (_, module) = modules.iter().find(|(stem, _)| stem == name)?;
    let (typed, _) =
        infer::infer_partial(module, &resolved, declarations, modules);
    let mut source = Source {
        home: Origin::File(name.into()),
        label: format!("Library {name}"),
        page: format!("library-{}.md", hex(name)),
        text: text.into(),
        module: module.clone(),
        resolved,
        typed: typed.documentation,
        cards: Vec::new(),
    };
    source.cards = cards(&source, &source.resolved.exports);
    Some(source)
}

fn supplied_text(profile: SourceProfile, name: &str) -> Option<&'static str> {
    profile
        .declaration_sources()
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, text)| *text)
}

fn target_homes(target: &Target, homes: &mut BTreeSet<Origin>) {
    match target {
        Target::Value { origin, .. }
        | Target::Type { origin, .. }
        | Target::Constructor { origin, .. }
        | Target::Module(origin) => {
            homes.insert(origin.clone());
        }
        Target::TypeMember { ty, .. } => target_homes(ty, homes),
        Target::Members { head, .. } => target_homes(head, homes),
        _ => {}
    }
}
