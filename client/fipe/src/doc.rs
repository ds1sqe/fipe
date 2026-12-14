//! Explicit Markdown API export from the original, checked source graph.
use cards::cards;
use exports::{canonical, declared_exports, target_homes};
use fipe_ast::ast::Module;
use fipe_base::token::Span;
use fipe_check::check;
use fipe_host::SourceProfile;
use fipe_host_runner::{File, Graph, PrepareProfile};
use fipe_library::library::Prepared;
use fipe_semantic::{
    decl::{self, Declarations},
    infer,
    resolve::{self, Origin, Resolved, Target},
    typed::DocumentationLink,
};
use render::{register_parameters, render};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

mod cards;
mod exports;
mod render;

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
            // Aliases keep the target site. Implementations use their own.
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
    let graph = Graph::read_in(input, profile)
        .map_err(|error| (2, error.to_string()))?;
    let declarations = profile.declarations();
    let prepared = profile.prepared();
    let (entry, module) = graph.entry();
    let options = check::Options::default();
    prepared
        .as_ref()
        .map_or_else(
            || {
                check::check_at(
                    module,
                    &declarations,
                    graph.modules(),
                    options,
                    Some(entry.stem()),
                )
            },
            |prepared| {
                check::check_prepared_files_at(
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

fn hex(value: &str) -> String {
    use std::fmt::Write as _;
    let mut result = String::new();
    for byte in value.bytes() {
        write!(result, "{byte:02x}").expect("string write");
    }
    result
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
#[path = "doc_tests.rs"]
mod tests;
