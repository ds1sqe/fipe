//! The producer of a package's `.fipei` interface file.
use crate::{
    infer::declarations::Reach,
    meter::declarations::{DeclarationMeter, Limits},
    resolve::sources::Prepared,
};
use alloc::{collections::BTreeSet, vec::Vec};
use fipe_base::artifact::{
    ArtifactLimits, InterfaceArtifact, PairError, WriteError,
};

mod collect;
mod encode;
mod lineage;
mod members;
mod model;
mod pair;
mod paths;
mod sources;

use collect::Refused;
use model::Model;
use sources::Sources;

impl Prepared {
    /// Writes the `.fipei` interface of package `package`: the public
    /// members `exports` name, with the declarations, documentation and
    /// dependencies of each, the digest of each source's exact bytes and
    /// revisions that follow `previous`.
    ///
    /// An export is a module name, a dot, then a member name or
    /// `Type.member`. The module is the longest prefix that names a
    /// library source, a host module or `commands`. The path follows
    /// public `use` items to the member they stand for, so aliases share
    /// one member record. A type wins over a value of the same name. The
    /// order of `exports` does not matter and the output is sorted.
    ///
    /// Revisions come only from `previous`: with none, every revision is
    /// 1; when nothing changed, the output equals `previous`; otherwise
    /// the package takes the next revision, a new or changed source takes
    /// it too and an unchanged source keeps its own. The output is charged
    /// against `limits` before it grows, so
    /// [`InterfaceArtifact::parse`] accepts it with the same `limits`,
    /// and two writes of one input are byte-equal. A binding or impl
    /// member with no written type is recorded with its whole text as its
    /// declaration and with the members its body calls among its
    /// dependencies, because its body is what fixes its type. `interface`
    /// bounds the work of checking the declarations and walking each
    /// contract.
    ///
    /// # Errors
    ///
    /// [`WriteError`]: an empty package name or one with a NUL, an export
    /// that names no public member (or repeats a path), a source that
    /// does not hold the text its module came from, a `previous` of
    /// another package, a revision that cannot advance, a ceiling, or
    /// declarations that do not check.
    ///
    /// ```
    /// use fipe_base::artifact::{ArtifactLimits, InterfaceArtifact};
    /// use fipe_base::meter::declarations::Limits;
    /// use fipe_lex::lex::lex;
    /// use fipe_parse::parse::parse;
    /// use fipe_semantic::{
    ///     decl::Declarations,
    ///     resolve::sources::{Data, OwnedSource, Prepared},
    /// };
    /// use std::rc::Rc;
    ///
    /// let text = "## Twice.\npub twice: Integer -> Integer = x => x + x\n";
    /// let prepared = Prepared(Rc::new(Data {
    ///     modules: vec![("lib".into(), parse(lex(text)).unwrap())],
    ///     sources: vec![OwnedSource {
    ///         name: "lib".into(),
    ///         text: text.into(),
    ///         dependencies: vec![],
    ///     }],
    ///     bindings: vec![],
    ///     declarations: Declarations::new(),
    /// }));
    /// let bytes = prepared
    ///     .write_interface(
    ///         "pkg",
    ///         &["lib.twice"],
    ///         None,
    ///         ArtifactLimits::default(),
    ///         Limits::default(),
    ///     )
    ///     .unwrap();
    /// let view = InterfaceArtifact::parse(&bytes, ArtifactLimits::default())
    ///     .unwrap();
    /// assert_eq!((view.package(), view.revision()), ("pkg", 1));
    /// assert_eq!(view.exports().len(), 1);
    /// assert_eq!(view.exports()[0].path, "lib.twice");
    /// assert!(view.sources().iter().any(|s| s.name == "lib"));
    /// ```
    pub fn write_interface(
        &self,
        package: &str,
        exports: &[&str],
        previous: Option<&InterfaceArtifact<'_>>,
        limits: ArtifactLimits,
        interface: Limits,
    ) -> Result<Vec<u8>, WriteError> {
        if package.is_empty() || package.contains('\0') {
            return Err(WriteError::Package);
        }
        if previous.is_some_and(|earlier| earlier.package() != package) {
            return Err(WriteError::Lineage);
        }
        let sources = Sources::of(self);
        let mut meter = DeclarationMeter::new(interface);
        let unretained = sources
            .first_unretained(&mut meter)
            .map_err(WriteError::Interface)?;
        if let Some(source) = unretained {
            let prefix = alloc::format!("{}.", source.name);
            let export = exports
                .iter()
                .position(|path| path.starts_with(&prefix))
                .unwrap_or(exports.len());
            return Err(WriteError::Unretained { export });
        }
        let declarations = self.declarations();
        let context = self.context();
        let mut resolved = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, path) in exports.iter().enumerate() {
            if !seen.insert(path) {
                return Err(WriteError::Export { index });
            }
            let found = paths::resolve(&sources, declarations, context, path)
                .ok_or(WriteError::Export { index })?;
            resolved.push(found);
        }
        let mut reach = Reach::new(declarations, context, interface)
            .map_err(WriteError::Interface)?;
        let collected = collect::collect(&sources, &mut reach, &resolved)
            .map_err(|refused| match refused {
                Refused::Export(index) => WriteError::Export { index },
                Refused::Interface(error) => WriteError::Interface(error),
            })?;
        let mut model = Model::build(&sources, &collected, exports)
            .map_err(|_| WriteError::Limit)?;
        lineage::assign(&mut model, previous)?;
        encode::encode(package, &model, limits)
    }

    /// Checks that `artifact`, the `.fipei` of package `package` at
    /// `revision`, belongs to the sources this owner holds.
    ///
    /// The package name and the revision are compared first. A source
    /// whose revision is 0 or above the package revision is refused next,
    /// as `Source` at the first such source: the owner never writes one.
    /// Then the interface is written again with the export paths of
    /// `artifact` and `artifact` itself as the earlier interface, under
    /// `limits` and `interface`, and the result is compared with `artifact`
    /// record by record. Nothing changed in the owner exactly when the
    /// two are equal; the walk only names the first record that is not.
    /// Exports the owner has beyond those of `artifact` are allowed. The
    /// checker's compatibility test is not used: equal digests and equal
    /// declaration text from this checker are stricter.
    ///
    /// Pairing proves the content and that the revisions are possible, not
    /// the history: the owner holds no earlier revision, so a file at
    /// package revision 3 pairs whether an unchanged source first appeared
    /// at revision 1, 2 or 3.
    ///
    /// # Errors
    ///
    /// [`PairError`]: another package or revision; the first source,
    /// member or export that differs (an export that names no public
    /// member of the owner counts as one); or, as `Write`, a refusal of
    /// writing the interface again (a ceiling, declarations that do not
    /// check, a source that does not match its text, or a revision that
    /// cannot advance).
    ///
    /// ```
    /// use fipe_base::artifact::{ArtifactLimits, InterfaceArtifact, PairError};
    /// use fipe_base::meter::declarations::Limits;
    /// use fipe_lex::lex::lex;
    /// use fipe_parse::parse::parse;
    /// use fipe_semantic::{
    ///     decl::Declarations,
    ///     resolve::sources::{Data, OwnedSource, Prepared},
    /// };
    /// use std::rc::Rc;
    ///
    /// let owner = |text: &str| {
    ///     Prepared(Rc::new(Data {
    ///         modules: vec![("lib".into(), parse(lex(text)).unwrap())],
    ///         sources: vec![OwnedSource {
    ///             name: "lib".into(),
    ///             text: text.into(),
    ///             dependencies: vec![],
    ///         }],
    ///         bindings: vec![],
    ///         declarations: Declarations::new(),
    ///     }))
    /// };
    /// let (limits, work) = (ArtifactLimits::default(), Limits::default());
    /// let text = "pub twice: Integer -> Integer = x => x + x\n";
    /// let bytes = owner(text)
    ///     .write_interface("pkg", &["lib.twice"], None, limits, work)
    ///     .unwrap();
    /// let view = InterfaceArtifact::parse(&bytes, limits).unwrap();
    /// let same = owner(text).pair_interface(&view, "pkg", 1, limits, work);
    /// assert_eq!(same, Ok(()));
    /// // One character of the source changed: the pair is refused at
    /// // source 1 (source 0 is the prelude, which the file records too).
    /// let edited = owner(&text.replace("x + x", "x * x"));
    /// assert_eq!(
    ///     edited.pair_interface(&view, "pkg", 1, limits, work),
    ///     Err(PairError::Source { index: 1 })
    /// );
    /// ```
    pub fn pair_interface(
        &self,
        artifact: &InterfaceArtifact<'_>,
        package: &str,
        revision: u64,
        limits: ArtifactLimits,
        interface: Limits,
    ) -> Result<(), PairError> {
        if artifact.package() != package {
            return Err(PairError::Package);
        }
        if artifact.revision() != revision {
            return Err(PairError::Revision);
        }
        // The owner writes no source revision above the package revision,
        // and the lineage copies the file's own, so only this check sees it.
        let impossible = artifact
            .sources()
            .iter()
            .position(|source| !(1..=revision).contains(&source.revision));
        if let Some(index) = impossible {
            return Err(PairError::Source { index });
        }
        let paths: Vec<&str> = artifact
            .exports()
            .iter()
            .map(|export| export.path)
            .collect();
        let bytes = self
            .write_interface(package, &paths, Some(artifact), limits, interface)
            .map_err(|error| match error {
                // A path of the artifact: its index is the artifact's own.
                WriteError::Export { index } => PairError::Export { index },
                other => PairError::Write(other),
            })?;
        // The writer charged `bytes` against `limits`, so the reader takes
        // them; a refusal can only be that ceiling.
        let again = InterfaceArtifact::parse(&bytes, limits)
            .map_err(|_| PairError::Write(WriteError::Limit))?;
        pair::compare(artifact, &again)
    }
}
