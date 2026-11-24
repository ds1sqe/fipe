//! Explicit Markdown API export from the original, checked source graph.
use fipe::{
    ast::{
        Entry, ExprKind, Field, ImplMember, Item, ItemKind, Member, Module,
        Name, PatternId, PatternKind, TypeId, TypeParameter,
    },
    decl::{Declarations, Kind, Namespace},
    documentation::{LogicalBlock, Text},
    library::Prepared,
    resolve::{Export, Origin, Resolved, Target},
    token::Span,
    typed::DocumentationLink,
};
use fipe_host::SourceProfile;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fmt::Write as _,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const USAGE: &str =
    "usage: fipe doc FILE -o DIR [--host-profile legacy|standard|none]";

pub fn run(arguments: &[OsString]) -> u8 {
    let Ok((input, output, profile)) = arguments_for(arguments) else {
        eprintln!("{USAGE}");
        return 2;
    };
    match generate(&input, &output, profile) {
        Ok(()) => 0,
        Err((status, error)) => {
            eprintln!("fipe doc: {error}");
            status
        }
    }
}

fn arguments_for(
    arguments: &[OsString],
) -> Result<(PathBuf, PathBuf, SourceProfile), ()> {
    let mut input = None;
    let mut output = None;
    let mut profile = None;
    let mut args = arguments.iter();
    let mut options = true;
    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
        } else if options && arg == "-o" && output.is_none() {
            output = Some(PathBuf::from(args.next().ok_or(())?));
        } else if options && arg == "--host-profile" && profile.is_none() {
            let name = args.next().and_then(|name| name.to_str()).ok_or(())?;
            profile = Some(crate::profile_named(name).ok_or(())?);
        } else if (options && arg.as_encoded_bytes().starts_with(b"-"))
            || input.is_some()
        {
            return Err(());
        } else {
            input = Some(PathBuf::from(arg));
        }
    }
    Ok((
        input.ok_or(())?,
        output.ok_or(())?,
        profile.unwrap_or_default(),
    ))
}

struct Source {
    home: Origin,
    label: String,
    page: String,
    text: String,
    module: Module,
    resolved: Resolved,
    typed: Vec<DocumentationLink>,
    cards: Vec<Card>,
}

struct Card {
    name: String,
    kind: &'static str,
    anchor: String,
    target: Option<Target>,
    site: Span,
    owner: Option<Span>,
    signature: String,
    alias: Option<Target>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Destination {
    page: String,
    anchor: String,
}

#[derive(Default)]
struct Registry {
    targets: BTreeMap<Target, Option<Destination>>,
    sites: BTreeMap<(Origin, Span), Option<Destination>>,
    anchors: BTreeSet<Destination>,
}

impl Registry {
    fn register(&mut self, source: &Source) -> Result<(), String> {
        let module = Destination {
            page: source.page.clone(),
            anchor: "module".into(),
        };
        self.insert_anchor(&module)?;
        unique(
            &mut self.targets,
            Target::Module(source.home.clone()),
            module,
        );
        for card in &source.cards {
            let destination = Destination {
                page: source.page.clone(),
                anchor: card.anchor.clone(),
            };
            self.insert_anchor(&destination)?;
            if let Some(target) = &card.target {
                unique(&mut self.targets, target.clone(), destination.clone());
            }
            // Aliases keep their canonical target; written providers use their own site.
            if card.alias.is_none() {
                unique(
                    &mut self.sites,
                    (source.home.clone(), card.site),
                    destination.clone(),
                );
            }
        }
        Ok(())
    }

    fn insert_anchor(
        &mut self,
        destination: &Destination,
    ) -> Result<(), String> {
        if !safe_component(&destination.page)
            || !safe_anchor(&destination.anchor)
            || !self.anchors.insert(destination.clone())
        {
            return Err(format!(
                "invalid or duplicate destination {destination:?}"
            ));
        }
        Ok(())
    }

    fn target(&self, target: &Target, home: &Origin) -> Option<&Destination> {
        if let Target::Local { site } = target {
            return self.sites.get(&(home.clone(), *site))?.as_ref();
        }
        self.targets.get(&canonical(target, home))?.as_ref()
    }

    fn link(
        &self,
        label: &str,
        destination: &Destination,
        emitted: &mut Vec<Destination>,
    ) -> String {
        assert!(self.anchors.contains(destination), "registered destination");
        emitted.push(destination.clone());
        format!("[{label}]({}#{})", destination.page, destination.anchor)
    }
}

fn unique<K: Ord>(
    map: &mut BTreeMap<K, Option<Destination>>,
    key: K,
    to: Destination,
) {
    map.entry(key)
        .and_modify(|prior| {
            if prior.as_ref() != Some(&to) {
                *prior = None;
            }
        })
        .or_insert(Some(to));
}

fn generate(
    input: &Path,
    output: &Path,
    profile: SourceProfile,
) -> Result<(), (u8, String)> {
    let graph = fipe_host::Graph::read_in(input, profile)
        .map_err(|error| (2, error.to_string()))?;
    let declarations = profile.declarations();
    let prepared = profile.prepared();
    let (entry, module) = graph.entry();
    let options = fipe::check::Options::default();
    prepared
        .as_ref()
        .map_or_else(
            || {
                fipe::check::check_at(
                    module,
                    &declarations,
                    graph.modules(),
                    options,
                    Some(entry.stem()),
                )
            },
            |prepared| {
                fipe::check::check_prepared_files_at(
                    module,
                    prepared,
                    graph.modules(),
                    options,
                    Some(entry.stem()),
                )
            },
        )
        .map_err(|errors| {
            (
                1,
                errors
                    .iter()
                    .map(|error| graph.diagnostic(error).to_string())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        })?;
    // The library's modules come first, as checking composed them.
    let mut modules = profile.library_modules();
    modules.extend_from_slice(graph.modules());
    let mut sources = Vec::new();
    for (index, (file, module)) in std::iter::once(graph.entry())
        .chain(graph.files())
        .enumerate()
    {
        sources.push(file_source(
            file,
            module,
            index == 0,
            &declarations,
            &modules,
        )?);
    }
    // Only referenced supplied homes get pages; their own documentation may reference others.
    let mut known: BTreeSet<_> =
        sources.iter().map(|source| source.home.clone()).collect();
    let mut at = 0;
    while at < sources.len() {
        let source = &sources[at];
        let homes = referenced_homes(source);
        for home in homes {
            if known.insert(home.clone()) {
                if let Some(source) = supplied(
                    profile,
                    &declarations,
                    prepared.as_ref(),
                    &modules,
                    home,
                ) {
                    sources.push(source);
                }
            }
        }
        at += 1;
    }
    sources[1..].sort_by(|left, right| left.page.cmp(&right.page));
    let mut registry = Registry::default();
    for source in &sources {
        registry.register(source).map_err(|error| (2, error))?;
    }
    for source in &sources {
        register_parameters(source, &mut registry)
            .map_err(|error| (2, error))?;
    }
    let mut emitted = Vec::new();
    let mut pages = BTreeMap::new();
    for source in &sources {
        let page = render(source, &sources, &registry, &mut emitted);
        pages.insert(source.page.clone(), page);
    }
    write_pages(output, &pages, &emitted).map_err(|error| (2, error))
}

fn file_source(
    file: &fipe_host::File,
    module: &Module,
    entry: bool,
    declarations: &Declarations,
    modules: &[(String, Module)],
) -> Result<Source, (u8, String)> {
    let (resolved, errors) = fipe::resolve::resolve_partial_at(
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
        fipe::infer::infer_partial(module, &resolved, declarations, modules);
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

fn referenced_homes(source: &Source) -> BTreeSet<Origin> {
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

fn supplied(
    profile: SourceProfile,
    declarations: &Declarations,
    prepared: Option<&Prepared>,
    modules: &[(String, Module)],
    home: Origin,
) -> Option<Source> {
    let (namespace, text, page) = match &home {
        Origin::Prelude => (
            &declarations.prelude,
            fipe::decl::prelude_source(),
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
    let (resolved, _) = fipe::resolve::resolve_declared_source(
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
        typed: fipe::infer::infer_declared_documentation(declarations, &home),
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
    let (resolved, _) = fipe::resolve::resolve_prepared_file(prepared, name)?;
    let (_, module) = modules.iter().find(|(stem, _)| stem == name)?;
    let (typed, _) =
        fipe::infer::infer_partial(module, &resolved, declarations, modules);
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

fn declared_exports(namespace: &Namespace, home: &Origin) -> Vec<Export> {
    let mut exports = Vec::new();
    for ty in &namespace.types {
        if ty.public {
            exports.push(Export {
                name: ty.name.clone(),
                span: ty.span,
                target: Target::Type {
                    origin: home.clone(),
                    name: ty.name.clone(),
                },
            });
        }
    }
    for ty in namespace.types.iter().filter(|ty| ty.public) {
        if let Kind::Type { constructors, .. } = &ty.kind {
            for constructor in constructors {
                let site = namespace.module.entries.iter().find_map(|entry| {
                    let Entry::Item(item) = entry else {
                        return None;
                    };
                    let ItemKind::Type { name, members, .. } = &item.kind
                    else {
                        return None;
                    };
                    if name.span != ty.span {
                        return None;
                    }
                    if constructor == &ty.name {
                        return Some(name.span);
                    }
                    members.iter().flatten().find_map(|member| match member {
                        Member::Constructor { name, .. }
                            if name.segments.join(".") == *constructor =>
                        {
                            Some(name.span)
                        }
                        _ => None,
                    })
                });
                if let Some(span) = site {
                    exports.push(Export {
                        name: constructor.clone(),
                        span,
                        target: Target::Constructor {
                            origin: home.clone(),
                            ty: ty.name.clone(),
                            name: constructor.clone(),
                        },
                    });
                }
            }
        }
    }
    for value in namespace.values.iter().filter(|value| value.public) {
        exports.push(Export {
            name: value.name.clone(),
            span: value.span,
            target: Target::Value {
                origin: home.clone(),
                name: value.name.clone(),
            },
        });
    }
    exports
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

fn canonical(target: &Target, home: &Origin) -> Target {
    let origin = |origin: &Origin| {
        if *origin == Origin::This {
            home.clone()
        } else {
            origin.clone()
        }
    };
    match target {
        Target::Value { origin: from, name } => Target::Value {
            origin: origin(from),
            name: name.clone(),
        },
        Target::Type { origin: from, name } => Target::Type {
            origin: origin(from),
            name: name.clone(),
        },
        Target::Constructor {
            origin: from,
            ty,
            name,
        } => Target::Constructor {
            origin: origin(from),
            ty: ty.clone(),
            name: name.clone(),
        },
        Target::Module(from) => Target::Module(origin(from)),
        Target::TypeMember { ty, member } => Target::TypeMember {
            ty: Box::new(canonical(ty, home)),
            member: member.clone(),
        },
        Target::Members { head, members } => Target::Members {
            head: Box::new(canonical(head, home)),
            members: members.clone(),
        },
        other => other.clone(),
    }
}

const fn kind(target: &Target) -> &'static str {
    match target {
        Target::Type { .. } => "type",
        Target::Constructor { .. } => "constructor",
        Target::Module(_) => "module",
        _ => "value",
    }
}

fn cards(source: &Source, exports: &[Export]) -> Vec<Card> {
    let mut cards = Vec::new();
    let mut seen = BTreeSet::new();
    for export in exports {
        let target = canonical(&export.target, &source.home);
        // Nominal tests can export the same identity in both resolver namespaces.
        if !seen.insert((export.name.clone(), target.clone(), export.span)) {
            continue;
        }
        let alias_owner = source.module.entries.iter().find_map(|entry| {
            let Entry::Item(item) = entry else {
                return None;
            };
            let ItemKind::Use { names } = &item.kind else {
                return None;
            };
            names
                .iter()
                .any(|name| name.binding_span() == export.span)
                .then_some(item.span)
        });
        let mut anchor = format!("{}-{}", kind(&target), hex(&export.name));
        if let Target::Constructor { ty, .. } = &target {
            anchor.push('-');
            anchor.push_str(&hex(ty));
        }
        let (owner, signature) = alias_owner.map_or_else(
            || signature(source, export),
            |owner| {
                anchor = format!("alias-{anchor}");
                (Some(owner), export.name.clone())
            },
        );
        cards.push(Card {
            name: export.name.clone(),
            kind: kind(&target),
            anchor,
            target: alias_owner.is_none().then_some(target.clone()),
            site: export.span,
            owner,
            signature,
            alias: alias_owner.map(|_| target),
        });
    }
    let exported_types: BTreeSet<_> = cards
        .iter()
        .filter_map(|card| match &card.target {
            Some(target @ Target::Type { .. }) => Some(target.clone()),
            _ => None,
        })
        .collect();
    for entry in &source.module.entries {
        let Entry::Item(item) = entry else {
            continue;
        };
        match &item.kind {
            ItemKind::Type { name, members, .. } => {
                let ty = Target::Type {
                    origin: source.home.clone(),
                    name: name.segments.join("."),
                };
                if exported_types.contains(&ty) {
                    type_fields(
                        source,
                        name,
                        members.as_deref().unwrap_or_default(),
                        &ty,
                        &mut cards,
                    );
                }
            }
            ItemKind::Impl {
                target,
                claim,
                members,
            } => {
                let Some(ty) = source
                    .resolved
                    .ty(*target)
                    .map(|ty| canonical(ty, &source.home))
                else {
                    continue;
                };
                if exported_types.contains(&ty) {
                    implementation_card(
                        source, item, *target, *claim, members, &ty, &mut cards,
                    );
                    member_cards(source, &ty, members, &mut cards);
                }
            }
            _ => {}
        }
    }
    cards
}

fn type_fields(
    source: &Source,
    name: &Name,
    members: &[Member],
    ty: &Target,
    cards: &mut Vec<Card>,
) {
    let owner = name.segments.join(".");
    for member in members {
        match member {
            Member::Field(field) => {
                field_card(source, ty, &owner, field, cards);
            }
            Member::Constructor { name, fields, .. } => {
                let constructor = name.segments.join(".");
                let target = Target::Constructor {
                    origin: source.home.clone(),
                    ty: owner.clone(),
                    name: constructor.clone(),
                };
                if cards
                    .iter()
                    .any(|card| card.target.as_ref() == Some(&target))
                {
                    for field in fields {
                        field_card(
                            source,
                            &target,
                            &format!("{owner}.{constructor}"),
                            field,
                            cards,
                        );
                    }
                }
            }
        }
    }
}

fn implementation_card(
    source: &Source,
    item: &Item,
    target: TypeId,
    claim: Option<TypeId>,
    members: &[ImplMember],
    ty: &Target,
    cards: &mut Vec<Card>,
) {
    if item.doc.is_none()
        || !members.iter().any(|member| {
            matches!(member, ImplMember::Named { public: true, .. })
        })
    {
        return;
    }
    let Target::Type { name: owner, .. } = ty else {
        return;
    };
    let stem = format!("implementation-{}", hex(owner));
    let count = cards
        .iter()
        .filter(|card| card.kind == "implementation" && card.name == *owner)
        .count();
    let anchor = if count == 0 {
        stem
    } else {
        format!("{stem}-{count}")
    };
    let node = source.module.ty(target).expect("resolved impl target");
    let mut signature =
        format!("impl {}", &source.text[node.span.start..node.span.end]);
    if let Some(node) = claim.and_then(|id| source.module.ty(id)) {
        signature.push_str(": ");
        signature.push_str(&source.text[node.span.start..node.span.end]);
    }
    cards.push(Card {
        name: owner.clone(),
        kind: "implementation",
        anchor,
        target: None,
        site: node.span,
        owner: Some(item.span),
        signature,
        alias: None,
    });
}

fn member_cards(
    source: &Source,
    ty: &Target,
    members: &[ImplMember],
    cards: &mut Vec<Card>,
) {
    let Target::Type { name: owner, .. } = ty else {
        return;
    };
    for member in members {
        if let ImplMember::Named {
            public: true,
            name,
            annotation,
            span,
            ..
        } = member
        {
            let member = name.segments.join(".");
            let stem = format!("member-{}-{}", hex(owner), hex(&member));
            let duplicates = cards
                .iter()
                .filter(|card| {
                    card.anchor == stem
                        || card.anchor.starts_with(&format!("{stem}-"))
                })
                .count();
            let anchor = if duplicates == 0 {
                stem
            } else {
                format!("{stem}-{duplicates}")
            };
            cards.push(Card {
                name: format!("{owner}.{member}"),
                kind: "member",
                anchor,
                target: Some(Target::TypeMember {
                    ty: Box::new(ty.clone()),
                    member: member.clone(),
                }),
                site: name.span,
                owner: Some(*span),
                signature: annotated(source, &member, *annotation),
                alias: None,
            });
        }
    }
}

fn field_card(
    source: &Source,
    target: &Target,
    owner: &str,
    field: &Field,
    cards: &mut Vec<Card>,
) {
    if !field.public {
        return;
    }
    let name = field.name.segments.join(".");
    cards.push(Card {
        name: format!("{owner}.{name}"),
        kind: "field",
        anchor: format!("field-{}-{}", hex(owner), hex(&name)),
        target: Some(Target::TypeMember {
            ty: Box::new(target.clone()),
            member: name.clone(),
        }),
        site: field.name.span,
        owner: Some(field.span),
        signature: annotated(source, &name, Some(field.ty)),
        alias: None,
    });
}

fn annotated(
    source: &Source,
    name: &str,
    annotation: Option<TypeId>,
) -> String {
    annotation.and_then(|id| source.module.ty(id)).map_or_else(
        || name.into(),
        |ty| format!("{name}: {}", &source.text[ty.span.start..ty.span.end]),
    )
}

fn binder_site(module: &Module, mut pattern: PatternId) -> Option<Span> {
    loop {
        match &module.pattern(pattern)?.kind {
            PatternKind::Name(name) | PatternKind::Default { name, .. } => {
                return Some(name.span)
            }
            PatternKind::Group(inner) => pattern = *inner,
            _ => return None,
        }
    }
}

fn signature(source: &Source, export: &Export) -> (Option<Span>, String) {
    for entry in &source.module.entries {
        match entry {
            Entry::Line(id) => {
                let Some(expr) = source.module.expr(*id) else {
                    continue;
                };
                if let ExprKind::Bind {
                    pattern,
                    annotation,
                    ..
                } = &expr.kind
                {
                    if source.module.pattern(*pattern).is_some_and(|pattern| {
                        contains(pattern.span, export.span)
                    }) {
                        return (
                            Some(expr.span),
                            annotated(
                                source,
                                &export.name,
                                annotation.filter(|_| {
                                    binder_site(&source.module, *pattern)
                                        == Some(export.span)
                                }),
                            ),
                        );
                    }
                }
            }
            Entry::Item(item) => match &item.kind {
                ItemKind::Declare { name, ty } if name.span == export.span => {
                    return (
                        Some(item.span),
                        annotated(source, &export.name, Some(*ty)),
                    );
                }
                ItemKind::Type {
                    name,
                    parameters,
                    base,
                    members,
                    resource,
                    ..
                } => {
                    if name.span == export.span {
                        if matches!(export.target, Target::Constructor { .. }) {
                            // A public constructor identity does not promise foreign construction.
                            return (
                                None,
                                format!(
                                    "{} (construction follows field privacy)",
                                    export.name
                                ),
                            );
                        }
                        return (
                            Some(item.span),
                            type_header(
                                source,
                                &export.name,
                                *resource,
                                parameters,
                                *base,
                            ),
                        );
                    }
                    for member in members.iter().flatten() {
                        if let Member::Constructor { name, span, .. } = member {
                            if name.span == export.span {
                                return (Some(*span), format!("{} (construction follows field privacy)", export.name));
                            }
                        }
                    }
                }
                _ => {}
            },
        }
    }
    (None, export.name.clone())
}

fn type_header(
    source: &Source,
    name: &str,
    resource: bool,
    parameters: &[TypeParameter],
    base: Option<TypeId>,
) -> String {
    let mut text =
        format!("type {}{}", if resource { "resource " } else { "" }, name);
    if !parameters.is_empty() {
        text.push('<');
        for (index, parameter) in parameters.iter().enumerate() {
            if index > 0 {
                text.push_str(", ");
            }
            text.push_str(&parameter.name.segments.join("."));
            if let Some(bound) =
                parameter.bound.and_then(|id| source.module.ty(id))
            {
                text.push_str(": ");
                text.push_str(&source.text[bound.span.start..bound.span.end]);
            }
            if let Some(default) =
                parameter.default.and_then(|id| source.module.ty(id))
            {
                text.push_str(" = ");
                text.push_str(
                    &source.text[default.span.start..default.span.end],
                );
            }
        }
        text.push('>');
    }
    if let Some(base) = base.and_then(|id| source.module.ty(id)) {
        text.push_str(": ");
        text.push_str(&source.text[base.span.start..base.span.end]);
    }

    text
}

const fn contains(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn render(
    source: &Source,
    sources: &[Source],
    registry: &Registry,
    emitted: &mut Vec<Destination>,
) -> String {
    let mut output = format!(
        "<a id=\"module\"></a>\n# {}\n\n",
        markdown_text(&source.label)
    );
    for other in sources {
        let destination = registry
            .target(&Target::Module(other.home.clone()), &source.home)
            .expect("registered module");
        output.push_str(&registry.link(
            &markdown_text(&other.label),
            destination,
            emitted,
        ));
        output.push_str("  \n");
    }
    output.push('\n');
    let blocks = source.module.logical_documentation_blocks();
    append_blocks(
        source,
        &blocks,
        None,
        "module",
        registry,
        emitted,
        &mut output,
    );
    let mut owners = BTreeSet::new();
    for card in &source.cards {
        write!(
            output,
            "<a id=\"{}\"></a>\n## {} `{}`\n\n",
            card.anchor, card.kind, card.name
        )
        .expect("string write");
        output.push_str(&fence(&card.signature));
        if let Some(target) = &card.alias {
            output.push_str("Re-export of ");
            if let Some(destination) = registry.target(target, &source.home) {
                output.push_str(&registry.link(
                    "original definition",
                    destination,
                    emitted,
                ));
            } else {
                output.push_str("an unavailable original definition");
            }
            output.push_str(".\n\n");
        }
        if let Some(owner) = card.owner.filter(|owner| owners.insert(*owner)) {
            append_blocks(
                source,
                &blocks,
                Some(owner),
                &card.anchor,
                registry,
                emitted,
                &mut output,
            );
        }
    }
    output
}

fn append_blocks(
    source: &Source,
    blocks: &[LogicalBlock<'_>],
    owner: Option<Span>,
    anchor: &str,
    registry: &Registry,
    emitted: &mut Vec<Destination>,
    output: &mut String,
) {
    let parameter_ids = parameter_ids(blocks, owner, anchor);
    for (index, block) in blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.owner == owner)
    {
        if let Some(parameter) = &block.parameter {
            let id = &parameter_ids[&index];
            let label = parameter
                .label
                .as_ref()
                .or(parameter.name.as_ref())
                .cloned()
                .unwrap_or_else(|| {
                    parameter.slot.map_or_else(
                        || "unresolved".into(),
                        |slot| format!("slot {slot}"),
                    )
                });
            write!(output, "<a id=\"{id}\"></a>\n### Parameter `{label}`\n\n")
                .expect("string write");
        }
        output.push_str(&prose(source, &block.text, registry, emitted));
        output.push_str("\n\n");
    }
    for issue in source.module.documentation_issues() {
        if blocks.iter().any(|block| {
            block.owner == owner
                && block.text.text_offset(issue.span.start).is_some()
        }) {
            write!(output, "Documentation attachment: {}.\n\n", issue.reason)
                .expect("string write");
        }
    }
}

fn parameter_ids(
    blocks: &[LogicalBlock<'_>],
    owner: Option<Span>,
    anchor: &str,
) -> BTreeMap<usize, String> {
    let arms: BTreeSet<_> = blocks
        .iter()
        .filter(|block| block.owner == owner)
        .filter_map(|block| block.parameter.as_ref()?.arm)
        .collect();
    let mut unknown = 0;
    let mut counts = BTreeMap::new();
    let mut result = BTreeMap::new();
    for (index, block) in blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.owner == owner)
    {
        let Some(parameter) = &block.parameter else {
            continue;
        };
        let identity = parameter.slot.map_or_else(
            || {
                unknown += 1;
                format!("unresolved-{unknown}")
            },
            |slot| format!("slot-{slot}"),
        );
        let arm = if arms.len() > 1 {
            format!(
                "-arm-{}",
                arms.iter()
                    .position(|arm| Some(*arm) == parameter.arm)
                    .map_or(0, |arm| arm + 1)
            )
        } else {
            String::new()
        };
        let stem = format!("{anchor}-parameter-{identity}{arm}");
        let count = counts.entry(stem.clone()).or_insert(0);
        let id = if *count == 0 {
            stem
        } else {
            format!("{stem}-{}", *count)
        };
        *count += 1;
        result.insert(index, id);
    }
    result
}

fn register_parameters(
    source: &Source,
    registry: &mut Registry,
) -> Result<(), String> {
    let blocks = source.module.logical_documentation_blocks();
    let mut owners = BTreeSet::new();
    for card in &source.cards {
        let Some(owner) = card.owner.filter(|owner| owners.insert(*owner))
        else {
            continue;
        };
        for (index, anchor) in parameter_ids(&blocks, Some(owner), &card.anchor)
        {
            let destination = Destination {
                page: source.page.clone(),
                anchor,
            };
            registry.insert_anchor(&destination)?;
            if let Some(site) = blocks[index]
                .parameter
                .as_ref()
                .and_then(|parameter| parameter.pattern)
                .and_then(|pattern| binder_site(&source.module, pattern))
            {
                unique(
                    &mut registry.sites,
                    (source.home.clone(), site),
                    destination,
                );
            }
        }
    }
    Ok(())
}

fn prose(
    source: &Source,
    text: &Text,
    registry: &Registry,
    emitted: &mut Vec<Destination>,
) -> String {
    let mut output = String::new();
    let mut at = 0;
    for link in fipe::documentation::parse_body(text).links {
        let destination = text.source_span(link.span).and_then(|span| {
            let resolved = source
                .resolved
                .documentation_links
                .iter()
                .find(|link| link.span == span)?;
            if !resolved.errors.is_empty() {
                return None;
            }
            let target = resolved.target.as_ref()?;
            if matches!(target, Target::Members { .. }) {
                let typed = source
                    .typed
                    .iter()
                    .find(|link| link.span == span && link.issues.is_empty())?;
                let (origin, site) =
                    typed.members.last()?.destination.as_ref()?;
                let origin = if *origin == Origin::This {
                    source.home.clone()
                } else {
                    origin.clone()
                };
                registry.sites.get(&(origin, *site))?.as_ref()
            } else {
                registry.target(target, &source.home)
            }
        });
        if let Some(destination) = destination {
            output.push_str(&text[at..link.span.start]);
            output.push_str(&registry.link(
                &format!("`{}`", link.target),
                destination,
                emitted,
            ));
            at = link.span.end;
        }
    }
    output.push_str(&text[at..]);
    output
}

fn markdown_text(text: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            if character.is_ascii_punctuation() {
                escaped.push('\\');
            }
            escaped.push(character);
        }
    }
    escaped
}

fn hex(value: &str) -> String {
    use std::fmt::Write as _;
    let mut result = String::new();
    for byte in value.bytes() {
        write!(result, "{byte:02x}").expect("string write");
    }
    result
}

fn fence(text: &str) -> String {
    let longest = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let ticks = "`".repeat(3.max(longest + 1));
    format!("{ticks}fipe\n{text}\n{ticks}\n\n")
}

fn safe_component(page: &str) -> bool {
    Path::new(page)
        .extension()
        .is_some_and(|extension| extension == "md")
        && page.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.')
        })
        && !page.contains("..")
}
fn safe_anchor(anchor: &str) -> bool {
    !anchor.is_empty()
        && anchor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn write_pages(
    directory: &Path,
    pages: &BTreeMap<String, String>,
    emitted: &[Destination],
) -> Result<(), String> {
    if pages.keys().any(|page| !safe_component(page)) {
        return Err("invalid page component".into());
    }
    fs::create_dir(directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    let result = (|| -> Result<(), String> {
        for (name, text) in pages {
            let path = directory.join(name);
            write_page(&path, text)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        verify_written(directory, emitted)
    })();
    result.map_err(|error| {
        format!(
            "{error}; incomplete destination {} left in place",
            directory.display()
        )
    })
}

fn write_page(path: &Path, text: &str) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(text.as_bytes())
}

fn verify_written(
    directory: &Path,
    emitted: &[Destination],
) -> Result<(), String> {
    let mut pages = BTreeMap::new();
    for destination in emitted {
        if !safe_component(&destination.page)
            || !safe_anchor(&destination.anchor)
        {
            return Err("invalid generated destination".into());
        }
        if !pages.contains_key(&destination.page) {
            let path = directory.join(&destination.page);
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if !metadata.is_file() {
                return Err(format!(
                    "{}: expected a regular generated page",
                    path.display()
                ));
            }
            pages.insert(
                destination.page.clone(),
                fs::read_to_string(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?,
            );
        }
        let anchor = format!("<a id=\"{}\"></a>", destination.anchor);
        if pages[&destination.page].matches(&anchor).count() != 1 {
            return Err(format!(
                "{}#{}: generated anchor must occur exactly once",
                destination.page, destination.anchor
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let directory = std::env::temp_dir().join(format!(
                "fipe-doc-verifier-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn verifier_reads_actual_files_and_refuses_missing_duplicate_or_escaping_targets(
    ) {
        let scratch = Scratch::new();
        let destination = Destination {
            page: "page.md".into(),
            anchor: "public".into(),
        };
        assert!(
            verify_written(&scratch.0, std::slice::from_ref(&destination))
                .is_err()
        );
        let path = scratch.0.join("page.md");
        fs::write(&path, "no anchor").unwrap();
        assert!(
            verify_written(&scratch.0, std::slice::from_ref(&destination))
                .is_err()
        );
        fs::write(&path, "<a id=\"public\"></a>\n").unwrap();
        assert!(
            verify_written(&scratch.0, std::slice::from_ref(&destination))
                .is_ok()
        );
        fs::write(&path, "<a id=\"public\"></a>\n<a id=\"public\"></a>")
            .unwrap();
        assert!(verify_written(&scratch.0, &[destination]).is_err());
        for page in [
            "../page.md",
            "/page.md",
            "sub/page.md",
            "x%2fy.md",
            "x?y.md",
        ] {
            assert!(verify_written(
                &scratch.0,
                &[Destination {
                    page: page.into(),
                    anchor: "public".into()
                }]
            )
            .is_err());
        }
    }

    #[test]
    fn registry_requires_unique_anchors_and_keeps_ambiguous_providers_unlinked()
    {
        let mut registry = Registry::default();
        let first = Destination {
            page: "index.md".into(),
            anchor: "one".into(),
        };
        let second = Destination {
            page: "index.md".into(),
            anchor: "two".into(),
        };
        assert!(registry.insert_anchor(&first).is_ok());
        assert!(registry.insert_anchor(&first).is_err());
        let key = Target::TypeMember {
            ty: Box::new(Target::Type {
                origin: Origin::Prelude,
                name: "T".into(),
            }),
            member: "get".into(),
        };
        unique(&mut registry.targets, key.clone(), first);
        unique(&mut registry.targets, key.clone(), second);
        assert!(registry.target(&key, &Origin::This).is_none());
    }

    #[test]
    fn declared_self_and_typed_fields_use_their_actual_host_home() {
        let text = "## Module [`item`].\n\n## Type [`Self`] [`Self.value`] [`Self.hidden`].\npub type Box { pub value: I64, hidden: I64 }\n## Value [`item.value`] [`item.hidden`].\npub item: Box\n";
        let mut declarations = Declarations::new();
        declarations.module("api", text).unwrap();
        let namespace = declarations.get_module("api").unwrap();
        let home = Origin::Host("api".into());
        let (resolved, _) = fipe::resolve::resolve_declared_source(
            &namespace.module,
            &declarations,
            &home,
        );
        let exports = declared_exports(namespace, &home);
        let mut source = Source {
            home: home.clone(),
            label: "Supplied api".into(),
            page: "host-617069.md".into(),
            text: text.into(),
            module: namespace.module.clone(),
            resolved,
            typed: fipe::infer::infer_declared_documentation(
                &declarations,
                &home,
            ),
            cards: Vec::new(),
        };
        source.cards = cards(&source, &exports);
        let mut registry = Registry::default();
        registry.register(&source).unwrap();
        register_parameters(&source, &mut registry).unwrap();
        let mut emitted = Vec::new();
        let sources = [source];
        let page = render(&sources[0], &sources, &registry, &mut emitted);
        assert!(page.contains("[`Self`](host-617069.md#type-426f78)"));
        for target in ["Self.value", "item.value"] {
            assert!(page.contains(&format!(
                "[`{target}`](host-617069.md#field-426f78-76616c7565)"
            )));
        }
        assert!(page.contains("[`Self.hidden`]"));
        assert!(page.contains("[`item.hidden`]"));
        assert!(!page.contains("## field `Box.hidden`"));
        let scratch = Scratch::new();
        write_pages(
            &scratch.0.join("output"),
            &BTreeMap::from([("host-617069.md".into(), page)]),
            &emitted,
        )
        .unwrap();
    }

    #[test]
    fn generated_fences_outgrow_backtick_runs_and_page_writes_never_truncate() {
        assert_eq!(
            fence("value: `a````b`"),
            "`````fipe\nvalue: `a````b`\n`````\n\n"
        );
        let scratch = Scratch::new();
        let path = scratch.0.join("page.md");
        fs::write(&path, "sentinel").unwrap();
        assert!(write_page(&path, "replacement").is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "sentinel");
    }
}
