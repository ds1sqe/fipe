//! The sources an interface can describe, and the check that each holds
//! the text its parsed module came from.
use crate::{
    ast::Module,
    decl::{Namespace, PRELUDE},
    lex::lex,
    meter::declarations::{DeclarationMeter, Error},
    parse::parse,
    resolve::{sources::Prepared, Origin},
};
use alloc::vec::Vec;
use fipe_base::artifact::SourceOrigin;

/// One source: its exact text and the module the owner holds for it.
pub(super) struct Source<'a> {
    pub origin: Origin,
    pub tag: SourceOrigin,
    pub name: &'a str,
    pub text: &'a str,
    /// `None` for a library source whose text has no module.
    pub module: Option<&'a Module>,
    /// The namespace that holds the module, for declaration sources.
    pub namespace: Option<&'a Namespace>,
}

/// Every source a `Prepared` holds, in the order of their artifact records.
pub(super) struct Sources<'a>(Vec<Source<'a>>);

impl<'a> Sources<'a> {
    pub(super) fn of(prepared: &'a Prepared) -> Self {
        let data = &*prepared.0;
        let declarations = &data.declarations;
        let namespace =
            |origin: Origin, tag: SourceOrigin, namespace: &'a Namespace| {
                Source {
                    origin,
                    tag,
                    name: &namespace.name,
                    text: namespace.text(),
                    module: Some(&namespace.module),
                    namespace: Some(namespace),
                }
            };
        let mut all = Vec::new();
        all.push(namespace(
            Origin::Prelude,
            SourceOrigin::Prelude,
            &declarations.prelude,
        ));
        if let Some(commands) = &declarations.commands {
            all.push(namespace(
                Origin::Commands,
                SourceOrigin::Commands,
                commands,
            ));
        }
        for host in &declarations.modules {
            all.push(namespace(
                Origin::Host(host.name.clone()),
                SourceOrigin::Host,
                host,
            ));
        }
        for source in &data.sources {
            all.push(Source {
                origin: Origin::File(source.name.clone()),
                tag: SourceOrigin::File,
                name: &source.name,
                text: &source.text,
                module: data
                    .modules
                    .iter()
                    .find(|(name, _)| *name == source.name)
                    .map(|(_, module)| module),
                namespace: None,
            });
        }
        all.sort_by(|a, b| {
            (a.tag as u8, a.name.as_bytes())
                .cmp(&(b.tag as u8, b.name.as_bytes()))
        });
        Self(all)
    }

    pub(super) fn all(&self) -> &[Source<'a>] {
        &self.0
    }

    pub(super) fn get(&self, origin: &Origin) -> Option<&Source<'a>> {
        self.0.iter().find(|source| source.origin == *origin)
    }

    /// The first source that does not hold the text its module came from.
    /// Parsing the text again is charged to `meter`.
    pub(super) fn first_unretained(
        &self,
        meter: &mut DeclarationMeter,
    ) -> Result<Option<&Source<'a>>, Error> {
        for source in &self.0 {
            if !source.retained(meter)? {
                return Ok(Some(source));
            }
        }
        Ok(None)
    }
}

impl Source<'_> {
    /// Whether the text parses to the module, and a namespace's tables
    /// still name what its module declares.
    fn retained(&self, meter: &mut DeclarationMeter) -> Result<bool, Error> {
        let Some(module) = self.module else {
            return Ok(false);
        };
        // The reader refuses a NUL in a name, so no record may carry one.
        if self.name.contains('\0') {
            return Ok(false);
        }
        meter.work(self.text.len() as u64 + 1)?;
        if self.tag == SourceOrigin::Prelude && self.text != PRELUDE {
            return Ok(false);
        }
        let Ok(parsed) = parse(lex(self.text)) else {
            return Ok(false);
        };
        meter.work(
            (module.expressions.len()
                + module.patterns.len()
                + module.types.len()
                + module.entries.len()) as u64,
        )?;
        Ok(parsed == *module
            && self
                .namespace
                .is_none_or(Namespace::metadata_matches_source))
    }
}
