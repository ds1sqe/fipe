//! Queries use original declarations and disposable inference/cache state.
use super::Infer;
use crate::{
    admission::{
        Error, Interface, Limits, Meter, SourceContract, SourceExpression,
    },
    ast::{
        self, Entry, ExprId, ExprKind, ItemKind, PatternId, PatternKind,
        TypeId, TypeKind,
    },
    decl::{Declarations, Kind},
    library::SourceContext,
    resolve::{self, Origin, Resolved, Target},
    token::Span,
    typed::{self, Selected},
    types::{Obligation, Type, TypeName, Var},
};
use alloc::{
    boxed::Box,
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    string::String,
    vec,
    vec::Vec,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    origin: Origin,
    owner: Option<TypeName>,
    name: String,
    claim: Option<Type>,
    shape: Type,
    owner_shape: Option<Type>,
    binders: usize,
}
impl Drop for Identity {
    fn drop(&mut self) {
        drop(crate::types::SourceTypes(vec![core::mem::replace(
            &mut self.shape,
            Type::Unit,
        )]));
        if let Some(ty) = self.claim.take() {
            drop(crate::types::SourceTypes(vec![ty]));
        }
        if let Some(ty) = self.owner_shape.take() {
            drop(crate::types::SourceTypes(vec![ty]));
        }
    }
}
fn nominal(ty: &Type) -> Option<TypeName> {
    match ty {
        Type::Named { name, .. } => Some(name.clone()),
        Type::Limited { name, .. } => nominal(name),
        _ => None,
    }
}
impl Identity {
    fn new(source: &SourceContract) -> Self {
        Self {
            origin: source.member.origin.clone(),
            owner: source.member.owner.as_ref().and_then(nominal),
            name: source.member.name.clone(),
            claim: source.member.claim.clone(),
            shape: source.scheme.ty.clone(),
            owner_shape: source.member.owner.clone(),
            binders: source.scheme.variables.len(),
        }
    }
}
enum Work {
    Source {
        source: Rc<SourceContract>,
        arguments: Vec<Type>,
    },
    Derived {
        ty: Type,
        kind: crate::ir::Derived,
        home: Origin,
    },
    Builtin {
        source: Rc<SourceContract>,
        callable: Type,
        home: Origin,
    },
}
/// A flat structural projection, with its own traversal order rather than AST IDs.
#[derive(Clone, Debug)]
pub struct Projection {
    identity: Identity,
    available: bool,
    atoms: Atoms,
    modules: Vec<Origin>,
    members: usize,
}
/// A projection's atoms. A check builds them; a compilation cache hit keeps
/// their stored bytes and decodes them on first use, as a run compares only
/// the projections its host calls select.
#[derive(Clone)]
struct Atoms {
    ready: core::cell::OnceCell<Vec<Atom>>,
    /// The entry's bytes for these atoms; empty when they were built.
    stored: Vec<u8>,
}
impl Atoms {
    fn built(atoms: Vec<Atom>) -> Self {
        Self {
            ready: core::cell::OnceCell::from(atoms),
            stored: Vec::new(),
        }
    }
    /// The atoms, decoded from the stored bytes on first use. The entry
    /// passed its checksum before anything here was read, so only a forged
    /// entry, which the trusted store excludes, can fail to decode; it reads
    /// as no atoms rather than a panic.
    fn get(&self) -> &[Atom] {
        self.ready.get_or_init(|| {
            use crate::admission::cache::{Codec, Reader};
            let mut input = Reader::new(&self.stored);
            <Vec<Atom> as Codec>::get(&mut input)
                .ok()
                .filter(|_| input.is_empty())
                .unwrap_or_default()
        })
    }
}
impl Atoms {
    /// The atoms as an entry stores them, behind their own text table;
    /// `None` when they nest too deeply to encode.
    fn encoded(&self) -> Option<Vec<u8>> {
        if !self.stored.is_empty() {
            return Some(self.stored.clone());
        }
        let atoms = self.get();
        let mut inner = crate::admission::cache::Writer::new();
        inner.uint(atoms.len() as u64);
        for atom in atoms {
            crate::admission::cache::Codec::put(atom, &mut inner);
        }
        inner.finish()
    }
}
impl core::fmt::Debug for Atoms {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.get().fmt(f)
    }
}
// Encoded apart, with their own text table, so a decode can keep the bytes
// and leave them for `Atoms::get`.
impl crate::admission::cache::Codec for Atoms {
    fn put(&self, out: &mut crate::admission::cache::Writer) {
        if !self.stored.is_empty() {
            out.blob(&self.stored);
            return;
        }
        match self.encoded() {
            Some(bytes) => out.blob(&bytes),
            None => out.fail(),
        }
    }
    fn get(
        input: &mut crate::admission::cache::Reader<'_>,
    ) -> crate::admission::cache::codec::Result<Self> {
        Ok(Self {
            ready: core::cell::OnceCell::new(),
            stored: input.blob()?.to_vec(),
        })
    }
}
crate::admission::cache::codec::codec_struct!(Projection {
    identity,
    available,
    atoms,
    modules,
    members
});
crate::admission::cache::codec::codec_struct!(Identity {
    origin,
    owner,
    name,
    claim,
    shape,
    owner_shape,
    binders
});
crate::admission::cache::codec::codec_enum!(Atom {
    Tag(a),
    Count(a),
    Bool(a),
    Text(a),
    Literal(a),
    Binary(a),
    Pipe(a),
    Call(a),
    Type(a),
    Obligations(a),
    Place(a),
    Global(a),
    Origin(a),
    Local(a),
    Derived(a),
    Cast(a),
    Forms(a),
    Bounds(a),
    Mode(a),
    Rebuild(a),
    Conversion(a),
});

impl Projection {
    /// The copy a compilation cache entry freezes: as
    /// [`Self::transfer_copy`] on the cache's uncharged meter, but with the
    /// atoms already in their stored form, so they are neither copied nor
    /// dropped again before they are written.
    pub(crate) fn cache_copy(
        &self,
        meter: &mut crate::admission::transfer::Meter,
    ) -> Result<Self, crate::admission::TransferError> {
        let Some(stored) = self.atoms.encoded() else {
            // Too deep to store; the entry is refused when it is written.
            return self.transfer_copy(meter);
        };
        Ok(Self {
            identity: self.identity.transfer_copy(meter)?,
            available: self.available,
            atoms: Atoms {
                ready: core::cell::OnceCell::new(),
                stored,
            },
            modules: self
                .modules
                .iter()
                .map(|module| meter.origin(module))
                .collect::<Result<_, _>>()?,
            members: self.members,
        })
    }
    /// The authenticated transfer owner may retain this actual projection.
    /// Copying it does not certify MIR, host membership or a destination run.
    #[expect(
        clippy::too_many_lines,
        reason = "explicit bounded copy of each private projection atom"
    )]
    pub(crate) fn transfer_copy(
        &self,
        meter: &mut crate::admission::transfer::Meter,
    ) -> Result<Self, crate::admission::TransferError> {
        use crate::admission::TransferBound;
        meter.node()?;
        meter.add(TransferBound::Bytes, 25)?;
        let mut copied = Self {
            identity: self.identity.transfer_copy(meter)?,
            available: self.available,
            atoms: Atoms::built(Vec::new()),
            modules: Vec::new(),
            members: self.members,
        };
        let source = self.atoms.get();
        let mut atoms = Vec::new();
        meter.payload::<Atom>(source.len())?;
        meter.grow(&mut atoms, source.len())?;
        for atom in source {
            meter.node()?;
            meter.add(TransferBound::Bytes, 1)?;
            let atom = match atom {
                Atom::Tag(tag) => {
                    meter.add(TransferBound::Bytes, 1)?;
                    Atom::Tag(*tag)
                }
                Atom::Count(count) | Atom::Local(count) => {
                    meter.add(TransferBound::Bytes, 8)?;
                    if matches!(atom, Atom::Count(_)) {
                        Atom::Count(*count)
                    } else {
                        Atom::Local(*count)
                    }
                }
                Atom::Bool(value) => {
                    meter.add(TransferBound::Bytes, 1)?;
                    Atom::Bool(*value)
                }
                Atom::Text(text) => Atom::Text(meter.text(text)?),
                Atom::Literal(literal) => {
                    Atom::Literal(meter.literal(literal)?)
                }
                Atom::Type(ty) => Atom::Type(
                    meter.source_type(ty)?.0.pop().expect("one type"),
                ),
                Atom::Bounds(types) => {
                    meter.payload::<Type>(types.len())?;
                    let mut copied = crate::types::SourceTypes::default();
                    meter.grow(&mut copied.0, types.len())?;
                    for ty in types {
                        copied.0.push(
                            meter.source_type(ty)?.0.pop().expect("one bound"),
                        );
                    }
                    Atom::Bounds(core::mem::take(&mut copied.0))
                }
                Atom::Obligations(obligations) => {
                    meter.payload::<Obligation>(obligations.len())?;
                    let mut copied = ProjectionObligations(Vec::new());
                    meter.grow(&mut copied.0, obligations.len())?;
                    for obligation in obligations {
                        meter.node()?;
                        meter.add(TransferBound::Bytes, 1)?;
                        let (left, right) = match obligation {
                            Obligation::Claim { head, class, .. } => {
                                (head, class)
                            }
                            Obligation::Member { head, ty, .. } => (head, ty),
                        };
                        let mut left = meter.source_type(left)?;
                        let mut right = meter.source_type(right)?;
                        copied.0.push(match obligation {
                            Obligation::Claim { dot, .. } => {
                                meter.add(TransferBound::Bytes, 16)?;
                                Obligation::Claim {
                                    head: left.0.pop().expect("head"),
                                    class: right.0.pop().expect("class"),
                                    dot: *dot,
                                }
                            }
                            Obligation::Member { name, dot, .. } => {
                                meter.add(TransferBound::Bytes, 16)?;
                                let name = meter.text(name)?;
                                Obligation::Member {
                                    head: left.0.pop().expect("head"),
                                    ty: right.0.pop().expect("member type"),
                                    name,
                                    dot: *dot,
                                }
                            }
                        });
                    }
                    Atom::Obligations(core::mem::take(&mut copied.0))
                }
                Atom::Global(identity) => {
                    meter.payload::<Identity>(1)?;
                    meter.allocation::<Identity>(1)?;
                    Atom::Global(Box::new(identity.transfer_copy(meter)?))
                }
                Atom::Origin(origin) => Atom::Origin(meter.origin(origin)?),
                Atom::Place(place) => {
                    use typed::Place as P;
                    meter.add(TransferBound::Bytes, 1)?;
                    Atom::Place(match place {
                        P::Binding(name) => P::Binding(meter.text(name)?),
                        P::Parameter(name) => {
                            meter.add(TransferBound::Bytes, 1)?;
                            P::Parameter(
                                name.as_deref()
                                    .map(|name| meter.text(name))
                                    .transpose()?,
                            )
                        }
                        P::Field { owner, name } => P::Field {
                            owner: meter.text(owner)?,
                            name: meter.text(name)?,
                        },
                        P::Part(index) => {
                            meter.add(TransferBound::Bytes, 8)?;
                            P::Part(*index)
                        }
                        P::Result => P::Result,
                        P::Element => P::Element,
                        P::Payload => P::Payload,
                    })
                }
                Atom::Forms(form) => {
                    meter.add(TransferBound::Bytes, 1)?;
                    Atom::Forms(match form {
                        crate::types::Lit::Int {
                            negative,
                            magnitude,
                        } => {
                            meter.add(TransferBound::Bytes, 1)?;
                            crate::types::Lit::Int {
                                negative: *negative,
                                magnitude: meter.magnitude(magnitude)?,
                            }
                        }
                        crate::types::Lit::Float { whole } => {
                            meter.add(TransferBound::Bytes, 1)?;
                            crate::types::Lit::Float {
                                whole:
                                    whole
                                        .as_ref()
                                        .map(|(negative, magnitude)| {
                                            meter
                                                .add(TransferBound::Bytes, 1)?;
                                            Ok::<
                                                _,
                                                crate::admission::TransferError,
                                            >(
                                                (
                                                *negative,
                                                meter.magnitude(magnitude)?,
                                            )
                                            )
                                        })
                                        .transpose()?,
                            }
                        }
                        crate::types::Lit::Text => crate::types::Lit::Text,
                        crate::types::Lit::Bytes => crate::types::Lit::Bytes,
                    })
                }
                // These are Copy enums with no data or allocation-bearing fields.
                Atom::Binary(_)
                | Atom::Pipe(_)
                | Atom::Call(_)
                | Atom::Derived(_)
                | Atom::Cast(_)
                | Atom::Mode(_)
                | Atom::Rebuild(_)
                | Atom::Conversion(_) => {
                    meter.add(TransferBound::Bytes, 1)?;
                    atom.clone()
                }
            };
            atoms.push(atom);
        }
        copied.atoms = Atoms::built(atoms);
        meter.payload::<Origin>(self.modules.len())?;
        meter.grow(&mut copied.modules, self.modules.len())?;
        for module in &self.modules {
            copied.modules.push(meter.origin(module)?);
        }
        Ok(copied)
    }
}

impl Identity {
    fn transfer_copy(
        &self,
        meter: &mut crate::admission::transfer::Meter,
    ) -> Result<Self, crate::admission::TransferError> {
        use crate::admission::TransferBound;
        meter.node()?;
        meter.add(TransferBound::Bytes, 11)?;
        let mut copied = Self {
            origin: meter.origin(&self.origin)?,
            owner: None,
            name: meter.text(&self.name)?,
            claim: None,
            shape: Type::Unit,
            owner_shape: None,
            binders: self.binders,
        };
        if let Some(owner) = &self.owner {
            copied.owner = Some(TypeName {
                origin: meter.origin(&owner.origin)?,
                name: meter.text(&owner.name)?,
            });
        }
        if let Some(claim) = &self.claim {
            copied.claim = meter.source_type(claim)?.0.pop();
        }
        copied.shape = meter.source_type(&self.shape)?.0.pop().expect("shape");
        if let Some(owner) = &self.owner_shape {
            copied.owner_shape = meter.source_type(owner)?.0.pop();
        }
        Ok(copied)
    }
}

struct ProjectionObligations(Vec<Obligation>);
impl Drop for ProjectionObligations {
    fn drop(&mut self) {
        for obligation in self.0.drain(..) {
            let (left, right) = match obligation {
                Obligation::Claim { head, class, .. } => (head, class),
                Obligation::Member { head, ty, .. } => (head, ty),
            };
            drop(crate::types::SourceTypes(vec![left, right]));
        }
    }
}

#[cfg(test)]
mod transfer_projection_tests {
    use super::*;
    use crate::admission::{
        transfer::Meter, RunBound, RunError, TransferError, TransferLimits,
    };

    #[test]
    fn stored_atoms_decode_on_first_use_as_they_were_built() {
        let mut declarations = Declarations::new();
        declarations
            .module(
                "io",
                "pub good: Integer -> Integer\npub show: Integer -> String",
            )
            .unwrap();
        let built =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let side = crate::admission::cache::Side::default();
        let (bytes, _) = crate::admission::cache::encode(
            &Rc::new(built.clone()),
            &side,
            None,
        )
        .unwrap();
        let (stored, ..) =
            crate::admission::cache::decode::<Rc<Interface>>(&bytes, None)
                .unwrap();
        assert_eq!(stored.projections.len(), 2);
        for (stored, built) in
            stored.projections.iter().zip(&*built.projections)
        {
            assert!(stored.atoms.ready.get().is_none(), "decoded eagerly");
            assert!(!built.atoms.get().is_empty());
            assert_eq!(stored.atoms.get(), built.atoms.get());
        }
        // Encoded again, the stored atoms keep their bytes.
        let (again, _) =
            crate::admission::cache::encode(&stored, &side, None).unwrap();
        assert_eq!(again, bytes);
        // Bytes that do not decode read as no atoms, not a panic.
        let forged = Atoms {
            ready: core::cell::OnceCell::new(),
            stored: vec![3, 0],
        };
        assert!(forged.get().is_empty());
    }

    #[test]
    fn actual_projection_copy_has_exact_bound_and_same_correspondence() {
        let mut declarations = Declarations::new();
        declarations
            .module("io", "pub good: Integer -> Integer")
            .unwrap();
        let interface =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        assert_eq!(interface.projections.len(), 1);
        let source = &interface.projections[0];
        let mut measured = Meter::new(TransferLimits::default()).unwrap();
        let copied = source.transfer_copy(&mut measured).unwrap();
        let required = measured.finish().run.nodes;
        let restored = Interface {
            members: Rc::clone(&interface.members),
            projections: Rc::new(vec![copied]),
            checked: Rc::clone(&interface.checked),
        };
        restored
            .compatible(&interface, &[0], Limits::default())
            .unwrap();
        for nodes in [required, required - 1] {
            let mut limits = TransferLimits::default();
            limits.run.nodes = nodes;
            let mut meter = Meter::new(limits).unwrap();
            let result = source.transfer_copy(&mut meter);
            if nodes == required {
                assert_eq!(
                    result.unwrap().atoms.get().len(),
                    source.atoms.get().len()
                );
            } else {
                assert!(matches!(
                    result,
                    Err(TransferError::Run(RunError::LimitExceeded {
                        bound: RunBound::Nodes,
                        ..
                    }))
                ));
            }
        }
    }
}
impl Drop for Projection {
    fn drop(&mut self) {
        let Some(atoms) = self.atoms.ready.get_mut() else {
            return;
        };
        for atom in atoms.drain(..) {
            match atom {
                Atom::Type(ty) => drop(crate::types::SourceTypes(vec![ty])),
                Atom::Bounds(types) => drop(crate::types::SourceTypes(types)),
                Atom::Obligations(obligations) => {
                    for obligation in obligations {
                        let (left, right) = match obligation {
                            Obligation::Claim { head, class, .. } => {
                                (head, class)
                            }
                            Obligation::Member { head, ty, .. } => (head, ty),
                        };
                        drop(crate::types::SourceTypes(vec![left, right]));
                    }
                }
                _ => (),
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Atom {
    Tag(u8),
    Count(usize),
    Bool(bool),
    Text(String),
    Literal(ast::Literal),
    Binary(ast::BinaryOp),
    Pipe(ast::PipeOp),
    Call(ast::CallStyle),
    Type(Type),
    Obligations(Vec<Obligation>),
    Place(typed::Place),
    Global(Box<Identity>),
    Origin(Origin),
    Local(usize),
    Derived(crate::ir::Derived),
    Cast(typed::CastRow),
    Forms(crate::types::Lit),
    Bounds(Vec<Type>),
    Mode(crate::ir::Mode),
    Rebuild(crate::ir::Rebuild),
    Conversion(crate::ir::ConversionMode),
}

const fn invalid(module: usize, site: Span) -> Error {
    Error::InvalidContract { module, site }
}

pub fn check(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    limits: Limits,
) -> Result<Interface, Error> {
    check_mode(declarations, SourceContext::raw(files), limits, false, None)
}

/// The same checked projector retains original Prelude entries only inside
/// the source-owned boundary, under its independent preparation meter.
pub fn check_context_bounded(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    run: Rc<crate::admission::RunMeter>,
) -> Result<Interface, Error> {
    check_mode(declarations, context, limits, true, Some(run))
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
std::thread_local! {
    static BYPASS_RESOLUTION: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

fn check_mode(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    capture_intrinsics: bool,
    run: Option<Rc<crate::admission::RunMeter>>,
) -> Result<Interface, Error> {
    #[cfg(test)]
    let mut probes = Probes {
        bypass: BYPASS_RESOLUTION.with(core::cell::Cell::get),
        ..Probes::default()
    };
    #[cfg(not(test))]
    let mut probes = Probes::default();
    check_with(
        declarations,
        context,
        limits,
        capture_intrinsics,
        run,
        &mut probes,
    )
}

#[allow(
    clippy::too_many_lines,
    reason = "the interface check's ordered phases share one meter and cache"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn check_with(
    declarations: &Declarations,
    context: SourceContext<'_>,
    limits: Limits,
    capture_intrinsics: bool,
    run: Option<Rc<crate::admission::RunMeter>>,
    probes: &mut Probes,
) -> Result<Interface, Error> {
    let files = context.files;
    let mut meter = run
        .map_or_else(|| Meter::new(limits), |run| Meter::with_run(limits, run));
    let declared_contexts = preflight_context(declarations, files, &mut meter)?;
    for (index, (context, origin)) in declared_contexts {
        if let Some(error) = super::check_declarations(&context, origin).first()
        {
            return Err(invalid(index, error.span));
        }
    }
    let cache = context.fresh_cache();
    let mut sources = Vec::new();
    let mut checked = Vec::new();
    for (module_index, (home, namespace)) in
        core::iter::once((Origin::Prelude, &declarations.prelude))
            .filter(|_| capture_intrinsics)
            .chain(declarations.commands.iter().map(|n| (Origin::Commands, n)))
            .chain(
                declarations
                    .modules
                    .iter()
                    .map(|n| (Origin::Host(n.name.clone()), n)),
            )
            .enumerate()
    {
        let module = &namespace.module;
        meter.work(
            (module.expressions.len()
                + module.patterns.len()
                + module.types.len()
                + 1) as u64,
        )?;
        let resolve_catalog = if capture_intrinsics {
            resolve::resolve_original_context_catalog
        } else {
            resolve::resolve_declared_catalog
        };
        if let Some(error) =
            resolve_catalog(module, declarations, &home, context).first()
        {
            return Err(invalid(module_index, error.span));
        }
        let resolve_source = if capture_intrinsics {
            resolve::resolve_original_context_source
        } else {
            resolve::resolve_declared_source_in_sources
        };
        let (source_resolved, errors) =
            resolve_source(module, declarations, &home, context);
        if let Some((site, _)) =
            errors.iter().find(|(_, errors)| !errors.is_empty())
        {
            return Err(invalid(module_index, *site));
        }
        let mut query = Infer::new(
            module,
            &source_resolved,
            declarations,
            files,
            None,
            &[],
            &cache,
        );
        query.capture_intrinsics = capture_intrinsics;
        query.declared_home = Some(home.clone());
        query.declare();
        query.declare_source_bindings();
        for declaration in &namespace.values {
            if matches!(declaration.kind, Kind::Type { .. }) {
                continue;
            }
            meter.members(1)?;
            meter.work(1)?;
            let source = if matches!(declaration.kind, Kind::Binding { .. }) {
                query
                    .declared_value(&home, &declaration.name, declaration.span)
                    .source_contract
            } else {
                let annotation = module
                    .entries
                    .iter()
                    .find_map(|entry| match entry {
                        Entry::Item(ast::Item {
                            kind: ItemKind::Declare { name, ty },
                            ..
                        }) if super::last(name) == declaration.name => {
                            Some(*ty)
                        }
                        _ => None,
                    })
                    .ok_or_else(|| invalid(module_index, declaration.span))?;
                let mut vars =
                    super::lower::Vars::new(super::lower::SelfKind::None);
                let scope = query
                    .scope(&home)
                    .ok_or_else(|| invalid(module_index, declaration.span))?;
                let (slots, result, self_spot) =
                    query.signature(&scope, annotation, &mut vars);
                query.original_signature(
                    crate::admission::Member {
                        origin: home.clone(),
                        owner: None,
                        name: declaration.name.clone(),
                        declaration: declaration.span,
                        claim: None,
                        provider: true,
                    },
                    &slots,
                    &result,
                    self_spot,
                    &vars,
                )
            };
            let Some(source) = source else {
                return Err(invalid(module_index, declaration.span));
            };
            sources.push(source);
        }
        for entry in &module.entries {
            if let Entry::Item(ast::Item {
                kind:
                    ItemKind::Impl {
                        target, members, ..
                    },
                ..
            }) = entry
            {
                let owner = match super::lower::named(module, *target) {
                    Some(owner) => owner,
                    // Original array implementations have no nominal owner word;
                    // original_supplied obtains their actual target from the impl.
                    None if capture_intrinsics && home == Origin::Prelude => {
                        String::new()
                    }
                    None => {
                        return Err(invalid(
                            module_index,
                            module.types[target.0].span,
                        ))
                    }
                };
                for member in members {
                    let ast::ImplMember::Named {
                        name,
                        annotation,
                        value,
                        ..
                    } = member
                    else {
                        continue;
                    };
                    meter.members(1)?;
                    meter.work(1)?;
                    let source = if value.is_none() {
                        query.original_supplied(
                            &home,
                            &owner,
                            module,
                            annotation.ok_or_else(|| {
                                invalid(module_index, name.span)
                            })?,
                            name,
                        )
                    } else {
                        let index = query
                            .items
                            .iter()
                            .position(|item| item.site == name.span)
                            .ok_or_else(|| invalid(module_index, name.span))?;
                        query.item_callee(index, name.span).source_contract
                    }
                    .ok_or_else(|| invalid(module_index, name.span))?;
                    sources.push(source);
                }
            }
        }
        if let Some(error) = query.state.errors.first() {
            return Err(invalid(module_index, error.span));
        }
        let (typed, errors) = query.finish();
        if let Some(error) = errors.first() {
            return Err(invalid(module_index, error.span));
        }
        let typed = Rc::new(typed);
        let source_resolved = Rc::new(source_resolved);
        for source in &sources {
            if source.member.origin == home {
                if let Some(body) = &source.body {
                    checked.push(typed::DeclaredExpression {
                        origin: home.clone(),
                        value: body.value,
                        resolved: Rc::clone(&source_resolved),
                        typed: Rc::clone(&typed).into(),
                    });
                }
            }
        }
    }
    // These are actual checked decisions produced while obtaining original
    // schemes; parsed defaults are kept parsed when the checker never used them.
    checked.extend(cache.expressions.borrow().values().cloned());
    for (stem, file) in cache.files.borrow().iter() {
        let home = Origin::File(stem.clone());
        if let Some((_, module)) = files.iter().find(|(name, _)| name == stem) {
            for entry in &module.entries {
                if let Entry::Line(id) = entry {
                    if let ExprKind::Bind { value, .. } =
                        module.expressions[id.0].kind
                    {
                        checked.push(typed::DeclaredExpression {
                            origin: home.clone(),
                            value,
                            resolved: Rc::clone(&file.resolved),
                            typed: Rc::clone(&file.typed).into(),
                        });
                    }
                }
            }
        }
    }
    let mut projections = Vec::new();
    for source in &sources {
        meter.work(checked.len() as u64)?;
        let mut projector = Projector::new(
            declarations,
            context,
            &sources,
            &checked,
            &mut meter,
            probes,
        );
        projector.contract(source)?;
        projector.drain()?;
        projections.push(Projection {
            identity: Identity::new(source),
            available: source_available(source, declarations),
            atoms: Atoms::built(projector.atoms),
            modules: projector
                .modules
                .into_iter()
                .filter(|origin| *origin != Origin::Prelude)
                .collect(),
            members: projector.dependencies.len()
                + projector.instances.len()
                + 1,
        });
    }
    #[cfg(test)]
    {
        probes.usage = Some(meter.usage());
    }
    Ok(Interface {
        members: Rc::new(crate::admission::Contracts(sources)),
        projections: Rc::new(projections),
        checked: Rc::new(checked),
    })
}

/// File-independent safety preconditions before the private Session can index
/// caller-supplied Namespace metadata. Full semantic context waits for real files.
pub fn preflight_declarations(
    declarations: &Declarations,
    limits: Limits,
    run: Rc<crate::admission::RunMeter>,
) -> Result<(), Error> {
    preflight_context(declarations, &[], &mut Meter::with_run(limits, run))
        .map(|_| ())
}

/// Copy the exact file set the original Last.loaded withdrawal will retain.
/// The AST arenas and every copied byte use the existing source preflight.
pub fn copy_files_without(
    files: &[(String, ast::Module)],
    without: &[String],
    limits: Limits,
    run: Rc<crate::admission::RunMeter>,
) -> Result<Vec<(String, ast::Module)>, Error> {
    let mut meter = Meter::with_run(limits, run);
    let mut copied = Vec::new();
    for (index, (stem, module)) in files.iter().enumerate() {
        let mut removed = false;
        for name in without {
            meter.work(
                (name.len() as u64).checked_add(stem.len() as u64).ok_or(
                    Error::LimitExceeded {
                        bound: crate::admission::Bound::Work,
                    },
                )?,
            )?;
            if name == stem {
                removed = true;
                break;
            }
        }
        if removed {
            continue;
        }
        meter.modules(1)?;
        validate(module, index, &mut meter)?;
        charge_module(module, &mut meter)?;
        meter.work(stem.len() as u64)?;
        copied.push((stem.clone(), module.clone()));
    }
    Ok(copied)
}

type DeclaredContext = (usize, (Declarations, Origin));
#[allow(
    clippy::too_many_lines,
    reason = "the declaration preflight's ordered checks share one meter"
)]
fn preflight_context(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    meter: &mut Meter,
) -> Result<Vec<DeclaredContext>, Error> {
    meter.modules(
        declarations.modules.len()
            + usize::from(declarations.commands.is_some())
            + files.len(),
    )?;
    // Preflight public source containers before invoking the checker, whose arena
    // indexing assumes parser-produced references.
    for (index, module) in core::iter::once(&declarations.prelude.module)
        .chain(declarations.commands.iter().map(|n| &n.module))
        .chain(declarations.modules.iter().map(|n| &n.module))
        .chain(files.iter().map(|(_, m)| m))
        .enumerate()
    {
        validate(module, index, meter)?;
    }
    for (index, namespace) in core::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(declarations.modules.iter())
        .enumerate()
    {
        // Charge the scan and its maximum error collection before validation.
        meter.work(
            (namespace.module.entries.len() as u64)
                .checked_mul(2)
                .ok_or(Error::LimitExceeded {
                    bound: crate::admission::Bound::Work,
                })?,
        )?;
        if let Some(error) = crate::decl::resource_errors(namespace).first() {
            return Err(invalid(index, error.span));
        }
        if let Some(error) = crate::decl::spots::check_with_work(
            &namespace.module,
            &mut |amount| meter.work(amount),
        )?
        .first()
        {
            return Err(invalid(index, error.span));
        }
    }
    if declarations.prelude.name != "prelude"
        || declarations
            .commands
            .as_ref()
            .is_some_and(|n| n.name != "commands")
    {
        return Err(invalid(0, declarations.prelude.module.span));
    }
    let mut homes = BTreeSet::new();
    for (offset, namespace) in declarations.modules.iter().enumerate() {
        meter.work(namespace.name.len() as u64)?;
        meter.work((namespace.name.len() as u64).checked_mul(4).ok_or(
            Error::LimitExceeded {
                bound: crate::admission::Bound::Work,
            },
        )?)?;
        if !crate::decl::valid_module_name(&namespace.name)
            || !homes.insert(namespace.name.as_str())
        {
            return Err(invalid(
                1 + usize::from(declarations.commands.is_some()) + offset,
                namespace.module.span,
            ));
        }
    }
    for (offset, namespace) in declarations.modules.iter().enumerate() {
        if declarations
            .module_conflict_with_work(
                &namespace.name,
                namespace,
                &mut |amount| meter.work(amount),
            )?
            .is_some()
        {
            return Err(invalid(
                1 + usize::from(declarations.commands.is_some()) + offset,
                namespace.module.span,
            ));
        }
    }
    let mut declared_contexts = Vec::new();
    for (index, namespace) in core::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(declarations.modules.iter())
        .enumerate()
    {
        let mut others = Vec::new();
        if index != 0 {
            meter.work(1)?;
            others.push(("prelude", &declarations.prelude.module));
            meter.work(declarations.modules.len() as u64)?;
            for other in &declarations.modules {
                if other.name != namespace.name {
                    meter.work(1)?;
                    others.push((other.name.as_str(), &other.module));
                }
            }
        }
        let mut errors = Vec::new();
        crate::decl::claims::check_with_work(
            &namespace.module,
            &others,
            &mut errors,
            &mut |amount| meter.work(amount),
        )?;
        if let Some(error) = errors.first() {
            return Err(invalid(index, error.span));
        }
        let context = namespace.declared_context_with_work(
            &others,
            &mut |name, module| {
                meter.work(1)?;
                meter.work(declarations.modules.len() as u64)?;
                let source = core::iter::once(&declarations.prelude)
                    .chain(declarations.commands.iter())
                    .chain(declarations.modules.iter())
                    .find(|namespace| namespace.name == name)
                    .ok_or_else(|| invalid(index, module.span))?;
                charge_module(module, meter)?;
                charge_metadata(source, meter)
            },
        )?;
        meter.work(2)?;
        declared_contexts.push((index, context));
    }
    // Preparation above reads ASTs and table names/sizes, never table locators.
    for (index, namespace) in core::iter::once(&declarations.prelude)
        .chain(declarations.commands.iter())
        .chain(declarations.modules.iter())
        .enumerate()
    {
        charge_metadata(namespace, meter)?;
        if !namespace.metadata_matches_source() {
            return Err(invalid(index, namespace.module.span));
        }
    }
    let mut stems = BTreeSet::new();
    for (stem, module) in files {
        meter.work(stem.len() as u64)?;
        if stem.is_empty() || !stems.insert(stem.as_str()) {
            return Err(invalid(0, module.span));
        }
    }
    for (offset, (_, module)) in files.iter().enumerate() {
        let index = 1
            + usize::from(declarations.commands.is_some())
            + declarations.modules.len()
            + offset;
        meter.work(module.entries.len() as u64)?;
        if module.resource_declarations() {
            return Err(invalid(index, module.span));
        }
        if let Some(error) =
            crate::decl::spots::check_with_work(module, &mut |amount| {
                meter.work(amount)
            })?
            .first()
        {
            return Err(invalid(index, error.span));
        }
    }
    Ok(declared_contexts)
}

pub fn compatible(
    target: &Interface,
    required: &Interface,
    selected: &[usize],
    limits: Limits,
) -> Result<(), Error> {
    let mut meter = Meter::new(limits);
    let mut modules = BTreeSet::new();
    for &index in selected {
        meter.work(1)?;
        let required = required
            .projections
            .get(index)
            .ok_or(Error::InvalidMember { required: index })?;
        meter.members(required.members)?;
        for origin in &required.modules {
            meter.work(origin_cost(origin))?;
            if modules.insert(origin) {
                meter.modules(1)?;
            }
        }
        matching_projection(target, required, index, &mut meter)?;
    }
    Ok(())
}
fn matching_projection(
    target: &Interface,
    required: &Projection,
    index: usize,
    meter: &mut Meter,
) -> Result<usize, Error> {
    let mut matched = None;
    let mut ambiguous = false;
    let mut has_identity = false;
    for (candidate_index, candidate) in target.projections.iter().enumerate() {
        meter.work(
            identity_cost(&candidate.identity)
                + identity_cost(&required.identity),
        )?;
        if candidate.identity.origin != required.identity.origin
            || candidate.identity.owner != required.identity.owner
            || candidate.identity.name != required.identity.name
            || candidate.identity.claim != required.identity.claim
        {
            continue;
        }
        has_identity = true;
        if required.available && !candidate.available {
            continue;
        }
        if equivalent(candidate.atoms.get(), required.atoms.get(), meter)? {
            ambiguous |= matched.replace(candidate_index).is_some();
        }
    }
    if matched.is_none() || ambiguous {
        return Err(if has_identity {
            Error::IncompatibleInterface { required: index }
        } else {
            Error::MissingMember { required: index }
        });
    }
    Ok(matched.expect("exactly one source correspondence"))
}

/// Resolve the actual target selector with the same complete source comparison.
pub fn corresponding(
    target: &Interface,
    required: &Interface,
    index: usize,
    limits: Limits,
    run: Rc<crate::admission::RunMeter>,
) -> Result<usize, Error> {
    let mut meter = Meter::with_run(limits, run);
    meter.work(1)?;
    let required = required
        .projections
        .get(index)
        .ok_or(Error::InvalidMember { required: index })?;
    meter.members(required.members)?;
    for origin in &required.modules {
        meter.work(origin_cost(origin))?;
        meter.modules(1)?;
    }
    matching_projection(target, required, index, &mut meter)
}

fn project_builtin_type(
    declarations: &Declarations,
    context: SourceContext<'_>,
    interface: &Interface,
    label: &str,
    meter: &mut Meter,
) -> Result<Vec<Atom>, Error> {
    meter.work(interface.checked.len() as u64)?;
    let mut probes = Probes::default();
    let mut projector = Projector::new(
        declarations,
        context,
        &interface.members,
        &interface.checked,
        meter,
        &mut probes,
    );
    projector.code_types(
        &Type::named(Origin::Prelude, label, Vec::new()),
        &Origin::Prelude,
    )?;
    projector.drain()?;
    Ok(projector.atoms)
}

pub fn compatible_builtin_type(
    declarations: &Declarations,
    context: SourceContext<'_>,
    required: &Interface,
    canonical_declarations: &Declarations,
    canonical: &Interface,
    label: &str,
    meter: &mut Meter,
) -> Result<(), Error> {
    meter.members(1)?;
    let original =
        project_builtin_type(declarations, context, required, label, meter)?;
    let builtin = project_builtin_type(
        canonical_declarations,
        SourceContext::raw(&[]),
        canonical,
        label,
        meter,
    )?;
    if equivalent(&builtin, &original, meter)? {
        Ok(())
    } else {
        Err(invalid(0, Span::default()))
    }
}

fn equivalent(
    a: &[Atom],
    b: &[Atom],
    meter: &mut Meter,
) -> Result<bool, Error> {
    meter.nodes(a.len().max(b.len()))?;
    if a.len() != b.len() {
        return Ok(false);
    }
    for (a, b) in a.iter().zip(b) {
        meter.work(atom_cost(a) + atom_cost(b))?;
        match (a, b) {
            (Atom::Bounds(a), Atom::Bounds(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                let mut used = vec![false; b.len()];
                for x in a {
                    let mut found = None;
                    for (i, y) in b.iter().enumerate() {
                        meter.work(type_cost(x) + type_cost(y))?;
                        if !used[i] && x == y {
                            found = Some(i);
                            break;
                        }
                    }
                    let Some(i) = found else { return Ok(false) };
                    used[i] = true;
                }
            }
            (Atom::Obligations(a), Atom::Obligations(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                let mut used = vec![false; b.len()];
                for x in a {
                    let mut found = None;
                    for (i, y) in b.iter().enumerate() {
                        meter.work(obligation_cost(x) + obligation_cost(y))?;
                        if !used[i] && x == y {
                            found = Some(i);
                            break;
                        }
                    }
                    let Some(i) = found else { return Ok(false) };
                    used[i] = true;
                }
            }
            _ if a != b => return Ok(false),
            _ => {}
        }
    }
    Ok(true)
}

#[allow(
    clippy::too_many_lines,
    reason = "one structural walk over every arena of a module"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn validate(
    module: &ast::Module,
    index: usize,
    meter: &mut Meter,
) -> Result<(), Error> {
    meter.nodes(
        module.expressions.len()
            + module.patterns.len()
            + module.types.len()
            + module.entries.len(),
    )?;
    charge_module(module, meter).map_err(|error| match error {
        Error::InvalidContract { site, .. } => invalid(index, site),
        other => other,
    })?;
    if !module.malformed.is_empty() || !module.errors.is_empty() {
        return Err(invalid(index, module.span));
    }
    meter.work(module.span.end as u64)?;
    let expr = |id: ExprId| {
        module
            .expr(id)
            .map(|_| ())
            .ok_or_else(|| invalid(index, module.span))
    };
    let pattern = |id: PatternId| {
        module
            .pattern(id)
            .map(|_| ())
            .ok_or_else(|| invalid(index, module.span))
    };
    let ty = |id: TypeId| {
        module
            .ty(id)
            .map(|_| ())
            .ok_or_else(|| invalid(index, module.span))
    };
    meter.work(module.expressions.len() as u64)?;
    for expression in &module.expressions {
        match &expression.kind {
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids) => {
                meter.work(ids.len() as u64)?;
                for id in ids {
                    expr(*id)?;
                }
            }
            ExprKind::Outcome {
                payload: Some(id), ..
            } => {
                expr(*id)?;
            }
            ExprKind::Instance { arguments, .. } => {
                meter.work(arguments.len() as u64)?;
                for id in arguments {
                    ty(*id)?;
                }
            }
            ExprKind::Record { fields, .. } => {
                meter.work(fields.len() as u64)?;
                for field in fields {
                    expr(field.value)?;
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => {
                expr(*callee)?;
                meter.work(arguments.len() as u64)?;
                for arg in arguments {
                    match arg.kind {
                        ast::ArgumentKind::Positional(id)
                        | ast::ArgumentKind::Flag {
                            value: Some(id), ..
                        } => expr(id)?,
                        ast::ArgumentKind::Flag { .. } => {}
                    }
                }
            }
            ExprKind::Field { value, .. } | ExprKind::Not { value, .. } => {
                expr(*value)?;
            }
            ExprKind::Binary { left, right, .. }
            | ExprKind::Pipe { left, right, .. } => {
                expr(*left)?;
                expr(*right)?;
            }
            ExprKind::Bind {
                pattern: p,
                annotation,
                value,
                ..
            } => {
                pattern(*p)?;
                if let Some(id) = annotation {
                    ty(*id)?;
                }
                expr(*value)?;
            }
            ExprKind::With { value, body, .. } => {
                expr(*value)?;
                expr(*body)?;
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                expr(*condition)?;
                expr(*then_body)?;
                if let Some(id) = else_body {
                    expr(*id)?;
                }
            }
            ExprKind::Arms(arms) => {
                meter.work(arms.len() as u64)?;
                for arm in arms {
                    meter.work(arm.patterns.len() as u64)?;
                    for id in &arm.patterns {
                        pattern(*id)?;
                    }
                    if let Some(id) = arm.guard {
                        expr(id)?;
                    }
                    expr(arm.body)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.patterns.len() as u64)?;
    for p in &module.patterns {
        match &p.kind {
            PatternKind::Constructor { payload, .. }
            | PatternKind::Group(payload) => pattern(*payload)?,
            PatternKind::Default { value, .. } => expr(*value)?,
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                meter.work(ids.len() as u64)?;
                for id in ids {
                    pattern(*id)?;
                }
            }
            PatternKind::Outcome {
                payload: Some(id), ..
            } => pattern(*id)?,
            PatternKind::Record { fields, .. } => {
                meter.work(fields.len() as u64)?;
                for field in fields {
                    if let Some(id) = field.pattern {
                        pattern(id)?;
                    }
                }
            }
            _ => {}
        }
    }
    meter.work(module.types.len() as u64)?;
    for t in &module.types {
        match &t.kind {
            TypeKind::Named { arguments, .. }
            | TypeKind::Sum(arguments)
            | TypeKind::Tuple(arguments)
            | TypeKind::Both(arguments)
            | TypeKind::Either(arguments) => {
                meter.work(arguments.len() as u64)?;
                for id in arguments {
                    ty(*id)?;
                }
            }
            TypeKind::Array { element, length } => {
                ty(*element)?;
                ty(*length)?;
            }
            TypeKind::Not(id) => ty(*id)?,
            TypeKind::Function { parameter, result } => {
                ty(*parameter)?;
                ty(*result)?;
            }
            TypeKind::Qualified {
                constraints,
                ty: id,
            } => {
                ty(*id)?;
                meter.work(constraints.len() as u64)?;
                for c in constraints {
                    match c.kind {
                        ast::ConstraintKind::Named { class, .. } => ty(class)?,
                        ast::ConstraintKind::Member { ty: id, .. } => ty(id)?,
                    }
                }
            }
            TypeKind::Labeled {
                ty: id, default, ..
            } => {
                ty(*id)?;
                if let Some(id) = default {
                    expr(*id)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.entries.len() as u64)?;
    for entry in &module.entries {
        match entry {
            Entry::Line(id) => expr(*id)?,
            Entry::Item(item) => match &item.kind {
                ItemKind::Use { names } => {
                    meter.work(names.len() as u64)?;
                    for name in names {
                        if name.segments.is_empty()
                            || name.parts.len() != name.segments.len()
                        {
                            return Err(invalid(index, item.span));
                        }
                    }
                }
                ItemKind::Declare { ty: id, .. } => ty(*id)?,
                ItemKind::Type {
                    parameters,
                    base,
                    members,
                    limits,
                    ..
                } => {
                    meter.work(parameters.len() as u64)?;
                    for p in parameters {
                        if let Some(id) = p.bound {
                            ty(id)?;
                        }
                        if let Some(id) = p.default {
                            ty(id)?;
                        }
                    }
                    if let Some(id) = base {
                        ty(*id)?;
                    }
                    meter.work(members.as_ref().map_or(0, Vec::len) as u64)?;
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                ty(field.ty)?;
                                if let Some(id) = field.default {
                                    expr(id)?;
                                }
                            }
                            ast::Member::Constructor { fields, .. } => {
                                meter.work(fields.len() as u64)?;
                                for field in fields {
                                    ty(field.ty)?;
                                    if let Some(id) = field.default {
                                        expr(id)?;
                                    }
                                }
                            }
                        }
                    }
                    meter.work(limits.len() as u64)?;
                    for limit in limits {
                        match limit {
                            ast::Limit::Test(id) => expr(*id)?,
                            ast::Limit::Member { ty: id, .. } => ty(*id)?,
                        }
                    }
                }
                ItemKind::Impl {
                    target,
                    claim,
                    members,
                } => {
                    ty(*target)?;
                    if let Some(id) = claim {
                        ty(*id)?;
                    }
                    meter.work(members.len() as u64)?;
                    for member in members {
                        match member {
                            ast::ImplMember::Named {
                                annotation,
                                value,
                                ..
                            } => {
                                if let Some(id) = annotation {
                                    ty(*id)?;
                                }
                                if let Some(id) = value {
                                    expr(*id)?;
                                }
                            }
                            ast::ImplMember::Constructor { arm, .. } => {
                                meter.work(arm.patterns.len() as u64)?;
                                for id in &arm.patterns {
                                    pattern(*id)?;
                                }
                                if let Some(id) = arm.guard {
                                    expr(id)?;
                                }
                                expr(arm.body)?;
                            }
                        }
                    }
                }
            },
        }
    }
    Ok(())
}

struct Projector<'a> {
    declarations: &'a Declarations,
    context: SourceContext<'a>,
    sources: &'a [Rc<SourceContract>],
    checked: Vec<typed::DeclaredExpression>,
    code_active: BTreeSet<(Origin, usize)>,
    contexts: Vec<SourceContract>,
    named_contexts: Vec<crate::admission::Named>,
    named_seen: BTreeSet<TypeName>,
    arenas: BTreeMap<Origin, Rc<ast::Module>>,
    source_cache: BTreeMap<(Origin, Span), Rc<SourceContract>>,
    pending: VecDeque<Work>,
    instances: Vec<(Origin, Span, Vec<Type>)>,
    walked: Vec<(Type, crate::ir::Derived)>,
    bindings: Vec<(Type, Type)>,
    builtins: Vec<(Span, Type)>,
    meter: &'a mut Meter,
    atoms: Vec<Atom>,
    dependencies: Vec<(Origin, Span)>,
    modules: BTreeSet<Origin>,
    locals: BTreeMap<Span, usize>,
    variables: Vec<(Var, Var)>,
    rigids: Vec<(String, Var)>,
    probes: &'a mut Probes,
}

/// Completed [`Projector::probe`] queries of one interface check.
///
/// A probe's checking remainder reads only its inputs, the declarations and
/// the files, and those are fixed for the whole check. Equal inputs therefore
/// give the same result and the same checked decisions, which a hit replays.
/// The memo lives only as long as one check, so it can never go stale.
#[derive(Default)]
struct Probes {
    /// The empty unit resolved against the declarations and files.
    empty: Option<Result<Rc<Resolved>, ()>>,
    /// Resolution reads these inputs plus this check's fixed declarations/files.
    expressions: BTreeMap<ExpressionInput, Rc<Resolved>>,
    /// Keyed by the probed expression.
    done: BTreeMap<(Origin, usize), Vec<Probed>>,
    #[cfg(test)]
    usage: Option<Limits>,
    /// Test-only bypass that re-runs every probe, for equality tests.
    bypass: bool,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ExpressionInput {
    origin: Origin,
    expression: usize,
    spots: Vec<(String, Span)>,
    owner: Option<String>,
}

impl Probes {
    fn resolved(
        &mut self,
        empty: &ast::Module,
        declarations: &Declarations,
        context: SourceContext<'_>,
    ) -> Result<Rc<Resolved>, ()> {
        let resolve = || {
            resolve::resolve_sources(empty, declarations, context)
                .map(Rc::new)
                .map_err(|_| ())
        };
        if self.bypass {
            return resolve();
        }
        self.empty.get_or_insert_with(resolve).clone()
    }
}

/// Everything a probe's query reads besides the expression, the
/// declarations and the files.
#[derive(PartialEq)]
struct ProbeInput {
    ty: Type,
    earlier: Vec<SlotInput>,
    owner: Option<Type>,
    predicate: bool,
    spots: Vec<(String, Span)>,
    reserve: usize,
}

/// A context slot's fields, in declaration order.
type SlotInput = (
    typed::Place,
    Option<String>,
    Type,
    bool,
    Option<usize>,
    Span,
);

/// One completed probe: its result and the decisions it appended to
/// `checked`.
struct Probed {
    input: ProbeInput,
    result: Option<typed::DeclaredExpression>,
    appended: Vec<typed::DeclaredExpression>,
}

impl<'a> Projector<'a> {
    fn new(
        declarations: &'a Declarations,
        context: SourceContext<'a>,
        sources: &'a [Rc<SourceContract>],
        checked: &'a [typed::DeclaredExpression],
        meter: &'a mut Meter,
        probes: &'a mut Probes,
    ) -> Self {
        Self {
            declarations,
            context,
            sources,
            checked: checked.to_vec(),
            code_active: BTreeSet::new(),
            contexts: Vec::new(),
            named_contexts: Vec::new(),
            named_seen: BTreeSet::new(),
            arenas: BTreeMap::new(),
            source_cache: BTreeMap::new(),
            pending: VecDeque::new(),
            instances: Vec::new(),
            walked: Vec::new(),
            bindings: Vec::new(),
            builtins: Vec::new(),
            meter,
            atoms: Vec::new(),
            dependencies: Vec::new(),
            modules: BTreeSet::new(),
            locals: BTreeMap::new(),
            variables: Vec::new(),
            rigids: Vec::new(),
            probes,
        }
    }
    fn atom(&mut self, atom: Atom) -> Result<(), Error> {
        self.meter.nodes(1)?;
        self.atoms.push(atom);
        Ok(())
    }
    fn global(&mut self, source: &SourceContract) -> Result<(), Error> {
        self.meter.nodes(1)?;
        self.meter.work(
            type_cost(&source.scheme.ty)
                + source.member.owner.as_ref().map_or(0, type_cost)
                + source.member.claim.as_ref().map_or(0, type_cost)
                + source.member.name.len() as u64
                + origin_cost(&source.member.origin),
        )?;
        self.atoms
            .push(Atom::Global(Box::new(Identity::new(source))));
        Ok(())
    }
    fn tag(&mut self, tag: u8) -> Result<(), Error> {
        self.atom(Atom::Tag(tag))
    }
    fn text(&mut self, text: &str) -> Result<(), Error> {
        self.meter.work(text.len() as u64)?;
        self.atom(Atom::Text(text.into()))
    }
    fn count(&mut self, count: usize) -> Result<(), Error> {
        self.atom(Atom::Count(count))
    }
    fn boolean(&mut self, value: bool) -> Result<(), Error> {
        self.atom(Atom::Bool(value))
    }
    fn optional_type(&mut self, ty: Option<&Type>) -> Result<(), Error> {
        self.boolean(ty.is_some())?;
        if let Some(ty) = ty {
            self.source_type(ty)?;
        }
        Ok(())
    }
    fn source_type(&mut self, ty: &Type) -> Result<(), Error> {
        self.meter.work(type_cost(ty))?;
        self.atom(Atom::Type(ty.clone()))
    }
    fn obligations(&mut self, obligations: &[Obligation]) -> Result<(), Error> {
        self.meter.work(obligations.len() as u64)?;
        self.atom(Atom::Obligations(obligations.to_vec()))
    }
    fn contract(&mut self, source: &SourceContract) -> Result<(), Error> {
        self.meter.work(
            type_cost(&source.scheme.ty)
                + source.named.len() as u64
                + source.places.len() as u64,
        )?;
        if let Some(body) = &source.body {
            self.arenas
                .entry(body.origin.clone())
                .or_insert_with(|| Rc::clone(&body.module));
        }
        for place in &source.places {
            if let Some(default) = &place.default {
                self.arenas
                    .entry(default.origin.clone())
                    .or_insert_with(|| Rc::clone(&default.module));
            }
        }
        self.contexts.push(source.clone());
        self.named_contexts.extend(source.named.iter().cloned());
        for named in &source.named {
            if let Some(name) = nominal(&named.shape.ty) {
                self.named_seen.insert(name);
            }
        }
        self.modules.insert(source.member.origin.clone());
        self.global(source)?;
        self.boolean(source.member.provider)?;
        self.optional_type(source.member.owner.as_ref())?;
        self.optional_type(source.member.claim.as_ref())?;
        self.count(source.scheme.variables.len())?;
        self.source_type(&source.scheme.ty)?;
        self.obligations(&source.scheme.obligations)?;
        self.count(source.scheme.literals.len())?;
        for (ty, form, _) in &source.scheme.literals {
            self.source_type(ty)?;
            self.atom(Atom::Forms(form.clone()))?;
        }
        self.count(source.self_spot.unwrap_or(usize::MAX))?;
        self.count(source.places.len())?;
        for place in &source.places {
            self.atom(Atom::Place(place.place.clone()))?;
            self.source_type(&place.ty)?;
            self.boolean(place.default.is_some())?;
            if let Some(value) = &place.default {
                self.code(value)?;
            }
        }
        let mut named: Vec<_> = source.named.iter().collect();
        named.sort_by_key(|named| nominal(&named.shape.ty));
        self.count(named.len())?;
        for named in named {
            self.named_schema(named)?;
        }
        Ok(())
    }
    fn named_schema(
        &mut self,
        named: &crate::admission::Named,
    ) -> Result<(), Error> {
        if let Some(name) = nominal(&named.shape.ty) {
            self.modules.insert(name.origin.clone());
            self.arenas
                .entry(name.origin)
                .or_insert_with(|| Rc::clone(&named.module));
        }
        self.source_type(&named.shape.ty)?;
        let public = named
            .module
            .entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Type { name, .. }
                        if nominal(&named.shape.ty)
                            .is_some_and(|ty| ty.name == super::last(name)) =>
                    {
                        Some(item.public)
                    }
                    _ => None,
                },
                Entry::Line(_) => None,
            })
            .unwrap_or(false);
        self.boolean(public)?;
        self.boolean(named.shape.resource)?;
        self.meter.work(
            u64::try_from(named.shape.parameter_kinds.len())
                .unwrap_or(u64::MAX),
        )?;
        if named.shape.parameter_kinds.len() != named.parameters.len()
            || named
                .shape
                .parameter_kinds
                .iter()
                .zip(&named.parameters)
                .any(|(shape, (kind, _, _))| shape != kind)
        {
            return Err(Error::InvalidContract {
                module: 0,
                site: Span::default(),
            });
        }
        self.count(named.parameters.len())?;
        for (kind, bound, default) in &named.parameters {
            self.boolean(*kind)?;
            self.meter.work(bound.iter().map(type_cost).sum())?;
            self.atom(Atom::Bounds(bound.clone()))?;
            self.optional_type(default.as_ref())?;
        }
        self.count(named.shape.bases.len())?;
        for base in &named.shape.bases {
            self.source_type(base)?;
        }
        self.obligations(&named.members)?;
        self.count(named.shape.constructors.len())?;
        for constructor in &named.shape.constructors {
            self.text(&constructor.name)?;
            self.count(constructor.fields.len())?;
            for field in &constructor.fields {
                self.text(&field.name)?;
                self.boolean(field.public)?;
                self.source_type(&field.ty)?;
                self.boolean(field.default.is_some())?;
                if let Some(default) = &field.default {
                    self.default(
                        default,
                        &nominal(&named.shape.ty)
                            .map_or(Origin::Prelude, |name| name.origin),
                        &named.module,
                    )?;
                }
            }
        }
        self.count(named.predicates.len())?;
        for predicate in &named.predicates {
            self.code(predicate)?;
        }
        Ok(())
    }
    fn code_types(&mut self, ty: &Type, home: &Origin) -> Result<(), Error> {
        fn names(ty: &Type, found: &mut Vec<TypeName>) {
            match ty {
                Type::Named { name, arguments } => {
                    found.push(name.clone());
                    for ty in arguments {
                        names(ty, found);
                    }
                }
                Type::Tuple(parts)
                | Type::Sum(parts)
                | Type::Either(parts)
                | Type::Both(parts) => {
                    for ty in parts {
                        names(ty, found);
                    }
                }
                Type::Not(ty) => names(ty, found),
                Type::Limited { name, meaning } => {
                    names(name, found);
                    names(meaning, found);
                }
                Type::Function { parameter, result }
                | Type::Array {
                    element: parameter,
                    length: result,
                } => {
                    names(parameter, found);
                    names(result, found);
                }
                _ => {}
            }
        }
        let ty = ty.rehome(home);
        let mut found = Vec::new();
        names(&ty, &mut found);
        if found.iter().all(|name| self.named_seen.contains(name)) {
            return Ok(());
        }
        self.meter.work(type_cost(&ty))?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, Span::default()))?;
        let cache = self.context.fresh_cache();
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.capture_contracts = false;
        let mut schemas = query.source_named(vec![ty]);
        if let Some(error) = query.state.errors.first() {
            return Err(invalid(0, error.span));
        }
        schemas.sort_by_key(|schema| nominal(&schema.shape.ty));
        schemas.retain(|schema| {
            nominal(&schema.shape.ty)
                .is_some_and(|name| self.named_seen.insert(name))
        });
        self.named_contexts.extend(schemas.iter().cloned());
        self.tag(224)?;
        self.count(schemas.len())?;
        for schema in &schemas {
            if let Some(name) = nominal(&schema.shape.ty) {
                self.modules.insert(name.origin);
            }
            self.named_schema(schema)?;
        }
        Ok(())
    }
    fn resolved_expression(
        &mut self,
        source: &SourceExpression,
        spots: &[(String, Span)],
        owner: Option<&str>,
    ) -> Result<Rc<Resolved>, Error> {
        let input = ExpressionInput {
            origin: source.origin.clone(),
            expression: source.value.0,
            spots: spots.to_vec(),
            owner: owner.map(String::from),
        };
        if !self.probes.bypass {
            if let Some(resolved) = self.probes.expressions.get(&input) {
                return Ok(Rc::clone(resolved));
            }
        }
        let (resolved, _) = resolve::resolve_declared_expression_in_sources(
            self.module(&source.origin)
                .ok_or_else(|| invalid(0, source.module.span))?,
            self.declarations,
            &source.origin,
            source.value,
            spots,
            owner,
            self.context,
        );
        let resolved = Rc::new(resolved);
        if !self.probes.bypass {
            self.probes.expressions.insert(input, Rc::clone(&resolved));
        }
        Ok(resolved)
    }
    fn arena(&mut self, origin: &Origin) -> Result<Rc<ast::Module>, Error> {
        if let Some(module) = self.arenas.get(origin) {
            return Ok(Rc::clone(module));
        }
        let module = self
            .module(origin)
            .ok_or_else(|| invalid(0, Span::default()))?;
        charge_module(module, self.meter)?;
        let module = Rc::new(module.clone());
        self.arenas.insert(origin.clone(), Rc::clone(&module));
        Ok(module)
    }
    fn checked_code(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        expression: &typed::DeclaredExpression,
    ) -> Result<(), Error> {
        if !self.code_active.insert((home.clone(), expression.value.0)) {
            self.tag(222)?;
            return Ok(());
        }
        let old_locals = core::mem::take(&mut self.locals);
        let old_variables = core::mem::take(&mut self.variables);
        let old_rigids = core::mem::take(&mut self.rigids);
        let source = SourceExpression {
            origin: home.clone(),
            module: self.arena(home)?,
            value: expression.value,
        };
        self.rigids = self.code_binders(&source)?.0;
        for (_, site) in code_scope(module, expression.value).0 {
            let index = self.locals.len();
            self.locals.insert(site, index);
        }
        self.expr(
            module,
            home,
            &expression.resolved,
            Some(&expression.typed),
            expression.value,
        )?;
        self.locals = old_locals;
        self.variables = old_variables;
        self.rigids = old_rigids;
        self.code_active.remove(&(home.clone(), expression.value.0));
        Ok(())
    }
    fn module(&self, origin: &Origin) -> Option<&'a ast::Module> {
        match origin {
            Origin::Prelude => Some(&self.declarations.prelude.module),
            Origin::Commands => {
                self.declarations.commands.as_ref().map(|n| &n.module)
            }
            Origin::Host(name) => {
                self.declarations.get_module(name).map(|n| &n.module)
            }
            Origin::File(name) => self
                .context
                .files
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, m)| m),
            _ => None,
        }
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn code_binders(
        &mut self,
        source: &SourceExpression,
    ) -> Result<(Vec<(String, Var)>, usize), Error> {
        if let Some(contract) = self.contexts.iter().rev().find(|contract| {
            contract.body.as_ref().is_some_and(|body| {
                body.origin == source.origin && body.value == source.value
            }) || contract.places.iter().any(|place| {
                place.default.as_ref().is_some_and(|default| {
                    default.origin == source.origin
                        && default.value == source.value
                })
            })
        }) {
            self.meter.work(
                (source.module.types.len() + source.module.entries.len() + 1)
                    as u64,
            )?;
            let empty = ast::Module::default();
            let resolved = self
                .probes
                .resolved(&empty, self.declarations, self.context)
                .map_err(|()| invalid(0, source.module.span))?;
            let cache = self.context.fresh_cache();
            let mut query = Infer::new(
                &empty,
                &resolved,
                self.declarations,
                self.context.files,
                None,
                &[],
                &cache,
            );
            query.capture_contracts = false;
            let binders = query.source_binders(contract);
            if let Some(error) = query.state.errors.first() {
                return Err(invalid(0, error.span));
            }
            return Ok(binders);
        }
        for named in &self.named_contexts {
            let relevant = named.predicates.iter().any(|p| p.origin == source.origin && p.value == source.value)
                || named.shape.constructors.iter().flat_map(|c| &c.fields).any(|f| matches!(&f.default, Some(typed::DefaultValue::Declared {origin,value}) if *origin == source.origin && *value == source.value));
            if relevant {
                if let Some(name) = nominal(&named.shape.ty) {
                    if let Some(module) = self.module(&name.origin) {
                        for entry in &module.entries {
                            if let Entry::Item(ast::Item {
                                kind:
                                    ItemKind::Type {
                                        name: found,
                                        parameters,
                                        ..
                                    },
                                ..
                            }) = entry
                            {
                                if super::last(found) == name.name {
                                    return Ok((
                                        parameters
                                            .iter()
                                            .enumerate()
                                            .map(|(i, p)| {
                                                (
                                                    super::last(&p.name),
                                                    Var(super::count(i)),
                                                )
                                            })
                                            .collect(),
                                        parameters.len(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok((Vec::new(), 0))
    }
    #[allow(
        clippy::too_many_lines,
        reason = "saves and restores projector state around one code walk"
    )]
    fn code(&mut self, source: &SourceExpression) -> Result<(), Error> {
        self.modules.insert(source.origin.clone());
        if !self
            .code_active
            .insert((source.origin.clone(), source.value.0))
        {
            self.tag(222)?;
            return Ok(());
        }
        let old_locals = core::mem::take(&mut self.locals);
        let old_variables = core::mem::take(&mut self.variables);
        let old_rigids = core::mem::take(&mut self.rigids);
        let (binders, _) = self.code_binders(source)?;
        self.rigids.clone_from(&binders);
        let (spots, owner) = code_scope(&source.module, source.value);
        for (_, site) in &spots {
            let index = self.locals.len();
            self.locals.insert(*site, index);
        }
        let checked = self
            .checked
            .iter()
            .find(|c| c.origin == source.origin && c.value == source.value)
            .cloned();
        let is_body = is_written_body(&source.module, source.value)
            || self.sources.iter().any(|s| {
                s.body.as_ref().is_some_and(|b| {
                    b.origin == source.origin && b.value == source.value
                })
            });
        if is_body {
            let checked =
                checked.ok_or_else(|| invalid(0, source.module.span))?;
            self.tag(220)?;
            self.expr(
                &source.module,
                &source.origin,
                &checked.resolved,
                Some(&checked.typed),
                source.value,
            )?;
        } else {
            // The source stays parsed. A disposable real checker query supplies
            // decisions without marking a lazy expression consumed or valid.
            self.tag(221)?;
            let resolved =
                self.resolved_expression(source, &spots, owner.as_deref())?;
            self.expr(
                &source.module,
                &source.origin,
                &resolved,
                None,
                source.value,
            )?;
            let head_default =
                resolve::declared_pattern_scope(&source.module, source.value)
                    .is_some();
            let parent = head_default
                .then(|| {
                    self.checked
                        .iter()
                        .find(|c| {
                            c.origin == source.origin
                                && is_written_body(&source.module, c.value)
                                && c.typed.expr(source.value).is_some()
                        })
                        .cloned()
                })
                .flatten();
            let probe = if parent.is_some() {
                parent
            } else {
                self.probe(source, &spots)?
            };
            self.boolean(probe.is_some())?;
            if let Some(probe) = probe {
                self.locals.clear();
                self.variables.clear();
                self.rigids.clone_from(&binders);
                if !head_default {
                    let (_, count) = self.code_binders(source)?;
                    self.variables.extend(
                        (0..count).map(|i| {
                            (Var(super::count(i)), Var(super::count(i)))
                        }),
                    );
                }
                for (_, site) in &spots {
                    let index = self.locals.len();
                    self.locals.insert(*site, index);
                }
                self.expr(
                    &source.module,
                    &source.origin,
                    &probe.resolved,
                    Some(&probe.typed),
                    source.value,
                )?;
            }
        }
        self.locals = old_locals;
        self.variables = old_variables;
        self.rigids = old_rigids;
        self.code_active
            .remove(&(source.origin.clone(), source.value.0));
        Ok(())
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one detached context query, built and read in order"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn probe(
        &mut self,
        source: &SourceExpression,
        spots: &[(String, Span)],
    ) -> Result<Option<typed::DeclaredExpression>, Error> {
        let mut context = None;
        for contract in self.contexts.iter().rev() {
            for (index, place) in contract.places.iter().enumerate() {
                if place.default.as_ref().is_some_and(|d| {
                    d.origin == source.origin && d.value == source.value
                }) {
                    let earlier = contract.places[..index]
                        .iter()
                        .filter_map(|p| {
                            let typed::Place::Parameter(Some(name)) = &p.place
                            else {
                                return None;
                            };
                            let site = spots.iter().find(|(n, _)| n == name)?.1;
                            Some(super::Slot {
                                place_kind: p.place.clone(),
                                name: Some(name.clone()),
                                ty: p.ty.clone(),
                                default: false,
                                value: None,
                                site,
                            })
                        })
                        .collect::<Vec<_>>();
                    context = Some((
                        place.ty.clone(),
                        earlier,
                        contract.member.owner.clone(),
                        false,
                    ));
                    break;
                }
            }
            if context.is_some() {
                break;
            }
        }
        for named in self.named_contexts.iter().rev() {
            if context.is_some() {
                break;
            }

            if named
                .predicates
                .iter()
                .any(|d| d.origin == source.origin && d.value == source.value)
            {
                context = Some((
                    super::prelude("Bool"),
                    Vec::new(),
                    Some(named.shape.ty.clone()),
                    true,
                ));
                break;
            }
            for constructor in &named.shape.constructors {
                for field in &constructor.fields {
                    if matches!(&field.default,Some(typed::DefaultValue::Declared{origin,value}) if *origin==source.origin && *value==source.value)
                    {
                        let earlier = constructor
                            .fields
                            .iter()
                            .filter_map(|f| {
                                let site =
                                    spots.iter().find(|(n, _)| *n == f.name)?.1;
                                Some(super::Slot {
                                    place_kind: typed::Place::Field {
                                        owner: nominal(&named.shape.ty)?.name,
                                        name: f.name.clone(),
                                    },
                                    name: Some(f.name.clone()),
                                    ty: f.ty.clone(),
                                    default: false,
                                    value: None,
                                    site,
                                })
                            })
                            .collect();
                        context = Some((
                            field.ty.clone(),
                            earlier,
                            Some(named.shape.ty.clone()),
                            false,
                        ));
                        break;
                    }
                }
            }
        }
        let Some((ty, mut earlier, owner, predicate)) = context else {
            return Ok(None);
        };
        self.meter.work(
            (source.module.expressions.len()
                + source.module.types.len()
                + source.module.patterns.len()
                + 1) as u64,
        )?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, source.module.span))?;
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for slot in &earlier {
            slot.ty.variables(&mut variables);
        }
        if let Some(owner) = &owner {
            owner.variables(&mut variables);
        }
        let (_, binder_count) = self.code_binders(source)?;
        let reserve = binder_count.max(
            variables
                .iter()
                .map(|v| v.0 as usize + 1)
                .max()
                .unwrap_or(0),
        );
        // Charges above are paid on a hit too, so metering is unchanged. The
        // origin names the module (`Projector::module`), so the expression
        // key is complete.
        let key = (source.origin.clone(), source.value.0);
        let input = ProbeInput {
            ty: ty.clone(),
            earlier: earlier
                .iter()
                .map(|slot| {
                    (
                        slot.place_kind.clone(),
                        slot.name.clone(),
                        slot.ty.clone(),
                        slot.default,
                        slot.value.map(|value| value.0),
                        slot.site,
                    )
                })
                .collect(),
            owner: owner.clone(),
            predicate,
            spots: spots.to_vec(),
            reserve,
        };
        if !self.probes.bypass {
            if let Some(probed) = self
                .probes
                .done
                .get(&key)
                .and_then(|done| done.iter().find(|p| p.input == input))
            {
                self.checked.extend(probed.appended.iter().cloned());
                return Ok(probed.result.clone());
            }
        }
        let checked_before = self.checked.len();
        let cache = self.context.fresh_cache();
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.capture_contracts = true;
        for _ in 0..reserve {
            query.fresh();
        }
        if let Some(owner) = owner.as_ref().filter(|_| predicate) {
            let limited = query.limited(owner.clone());
            earlier.push(super::Slot {
                place_kind: typed::Place::Parameter(Some(String::from("self"))),
                name: Some(String::from("self")),
                ty: super::meaning(&limited).clone(),
                default: false,
                value: None,
                site: spots
                    .first()
                    .map_or_else(Span::default, |(_, site)| *site),
            });
        }
        let slot = super::Slot {
            place_kind: typed::Place::Result,
            name: None,
            ty,
            default: true,
            value: Some(source.value),
            site: source
                .module
                .expr(source.value)
                .map_or_else(Span::default, |e| e.span),
        };
        let (_, valid) = query.declared_context(
            &source.origin,
            &slot,
            &earlier,
            slot.site,
            true,
            owner.as_ref(),
        );
        if valid.is_err() {
            return if predicate {
                Err(invalid(0, slot.site))
            } else {
                Ok(None)
            };
        }
        let result = cache
            .expressions
            .borrow()
            .get(&(source.origin.clone(), source.value.0))
            .cloned();
        self.checked
            .extend(cache.expressions.borrow().values().cloned());
        for (stem, file) in cache.files.borrow().iter() {
            let origin = Origin::File(stem.clone());
            if let Some(module) = self.module(&origin) {
                for entry in &module.entries {
                    if let Entry::Line(id) = entry {
                        if let ExprKind::Bind { value, .. } =
                            module.expressions[id.0].kind
                        {
                            self.checked.push(typed::DeclaredExpression {
                                origin: origin.clone(),
                                value,
                                resolved: Rc::clone(&file.resolved),
                                typed: Rc::clone(&file.typed).into(),
                            });
                        }
                    }
                }
            }
        }
        let appended = self.checked[checked_before..].to_vec();
        self.probes.done.entry(key).or_default().push(Probed {
            input,
            result: result.clone(),
            appended,
        });
        Ok(result)
    }
    fn source(
        &mut self,
        origin: &Origin,
        site: Span,
    ) -> Result<Rc<SourceContract>, Error> {
        self.meter.work(origin_cost(origin) + 1)?;
        let key = (origin.clone(), site);
        if let Some(source) = self.source_cache.get(&key) {
            return Ok(Rc::clone(source));
        }
        let source = if let Some(source) = self.sources.iter().find(|source| {
            source.member.origin == *origin && source.member.declaration == site
        }) {
            Rc::clone(source)
        } else {
            self.foreign_contract(origin, site)?
        };
        self.source_cache.insert(key, Rc::clone(&source));
        Ok(source)
    }
    fn dependency(&mut self, origin: &Origin, site: Span) -> Result<(), Error> {
        let source = self.source(origin, site)?;
        self.global(&source)?;
        if !self.dependencies.contains(&(origin.clone(), site)) {
            self.meter.members(1)?;
            self.dependencies.push((origin.clone(), site));
            self.meter.nodes(1)?;
            self.pending.push_back(Work::Source {
                source,
                arguments: Vec::new(),
            });
        }
        Ok(())
    }
    fn applied(&mut self, ty: &Type, home: &Origin) -> Result<Type, Error> {
        self.meter.work(type_cost(ty))?;
        let ty = ty.rehome(home);
        if self.bindings.is_empty() {
            return Ok(ty);
        }
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for (parameter, _) in &self.bindings {
            parameter.variables(&mut variables);
        }
        let mut next = variables.iter().map(|v| v.0).max().unwrap_or(0);
        let mut rigid = Vec::new();
        let mut replacements = Vec::new();
        for (parameter, argument) in &self.bindings {
            match parameter {
                Type::Var(var) => replacements.push((*var, argument.clone())),
                Type::Rigid(name) => {
                    next = next.checked_add(1).ok_or(Error::LimitExceeded {
                        bound: crate::admission::Bound::Nodes,
                    })?;
                    let var = Var(next);
                    rigid.push((name.clone(), var));
                    replacements.push((var, argument.clone()));
                }
                _ => return Err(invalid(0, Span::default())),
            }
        }
        Ok(crate::types::replace(
            &super::canonical_body_type(&ty, &rigid),
            &replacements,
        ))
    }
    fn instance(
        &mut self,
        origin: &Origin,
        site: Span,
        arguments: &[Type],
        home: &Origin,
    ) -> Result<(), Error> {
        if arguments.is_empty() {
            return Ok(());
        }
        let arguments = arguments
            .iter()
            .map(|ty| self.applied(ty, home))
            .collect::<Result<Vec<_>, _>>()?;
        if arguments
            .iter()
            .all(|ty| matches!(ty, Type::Var(_) | Type::Rigid(_)))
        {
            return Ok(());
        }
        self.meter.work(
            arguments.iter().map(type_cost).sum::<u64>()
                + self.instances.len() as u64,
        )?;
        let key = (origin.clone(), site, arguments.clone());
        if self.instances.contains(&key) {
            return Ok(());
        }
        let source = self.source(origin, site)?;
        if source.body.is_none() {
            return Ok(());
        }
        self.meter.members(1)?;
        self.instances.push(key);
        self.meter.nodes(1)?;
        self.pending.push_back(Work::Source { source, arguments });
        Ok(())
    }
    fn drain(&mut self) -> Result<(), Error> {
        while let Some(work) = self.pending.pop_front() {
            self.meter.work(1)?;
            match work {
                Work::Source { source, arguments } => {
                    self.bindings.clear();
                    self.locals.clear();
                    self.variables.clear();
                    self.rigids.clear();
                    self.tag(225)?;
                    self.global(&source)?;
                    self.count(arguments.len())?;
                    for argument in &arguments {
                        self.checked_type(argument, &source.member.origin)?;
                    }
                    if arguments.is_empty() {
                        self.contract(&source)?;
                    } else if let Some(body) = &source.body {
                        let checked = self
                            .checked
                            .iter()
                            .find(|c| {
                                c.origin == body.origin && c.value == body.value
                            })
                            .ok_or_else(|| {
                                invalid(0, source.member.declaration)
                            })?;
                        let parameters = checked
                            .typed
                            .body_parameters
                            .get(&(
                                source.member.declaration.start,
                                source.member.declaration.end,
                            ))
                            .ok_or_else(|| {
                                invalid(0, source.member.declaration)
                            })?;
                        if parameters.len() != arguments.len() {
                            return Err(invalid(0, source.member.declaration));
                        }
                        self.bindings =
                            parameters.iter().cloned().zip(arguments).collect();
                    }
                    if let Some(body) = &source.body {
                        self.code(body)?;
                    }
                    self.bindings.clear();
                }
                Work::Derived { ty, kind, home } => {
                    self.walk_derived(&ty, kind, &home)?;
                }
                Work::Builtin {
                    source,
                    callable,
                    home,
                } => self.walk_builtin(&source, &callable, &home)?,
            }
        }
        Ok(())
    }
    fn selected_arguments(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        selected: &Selected,
        arguments: &[Type],
    ) -> Result<(), Error> {
        self.selected(module, home, selected)?;
        if let Selected::Value { origin, site }
        | Selected::Declared { origin, site } = selected
        {
            let origin = if *origin == Origin::This {
                home
            } else {
                origin
            };
            if self.sources.iter().any(|s| {
                s.member.origin == *origin && s.member.declaration == *site
            }) || self
                .module(origin)
                .is_some_and(|m| written_at(m, *site).is_some())
            {
                self.instance(origin, *site, arguments, home)?;
            }
        }
        Ok(())
    }
    fn selected_prototype(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        selected: &Selected,
        arguments: &[Type],
        prototype: Option<&Type>,
    ) -> Result<(), Error> {
        self.selected_arguments(module, home, selected, arguments)?;
        if let Selected::Declared {
            origin: Origin::Prelude,
            site,
        } = selected
        {
            let source = self.source(&Origin::Prelude, *site)?;
            if !super::dispatch::walked_members(&source.member.name).is_empty()
            {
                if let Some(prototype) = prototype {
                    let callable = self.applied(prototype, home)?;
                    let key = (*site, callable.clone());
                    if !self.builtins.contains(&key) {
                        self.meter.nodes(1)?;
                        self.builtins.push(key);
                        self.pending.push_back(Work::Builtin {
                            source,
                            callable,
                            home: home.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }
    fn walk_builtin(
        &mut self,
        source: &SourceContract,
        callable: &Type,
        home: &Origin,
    ) -> Result<(), Error> {
        self.bindings.clear();
        self.meter.work(type_cost(callable))?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, source.member.declaration))?;
        let cache = self.context.fresh_cache();
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        let mut variables = Vec::new();
        callable.variables(&mut variables);
        if let Some(max) = variables.iter().map(|v| v.0).max() {
            for _ in 0..=max {
                query.fresh();
            }
        }
        let (original, obligations) =
            source.scheme.instantiate(&mut query.state.subst);
        if query.state.subst.unify(&original, callable).is_err() {
            return Err(invalid(0, source.member.declaration));
        }
        self.tag(228)?;
        self.global(source)?;
        self.checked_type(callable, home)?;
        let mut operations = Vec::new();
        for (member, receiverless) in
            super::dispatch::walked_members(&source.member.name)
        {
            for obligation in &obligations {
                let Obligation::Claim { head, class, .. } = obligation else {
                    continue;
                };
                let head = query.state.subst.apply(head);
                let class = query.state.subst.apply(class);
                for requirement in query.member_limits(
                    &class,
                    &head,
                    Span::default(),
                    &mut Vec::new(),
                ) {
                    let Obligation::Member { head, name, ty, .. } = requirement
                    else {
                        continue;
                    };
                    if name != *member
                        || matches!(
                            super::meaning(&head),
                            Type::Var(_) | Type::Rigid(_)
                        )
                    {
                        continue;
                    }
                    let argument = if let Type::Function { parameter, .. } = ty
                    {
                        Some(*parameter)
                    } else {
                        None
                    };
                    let operation = (head, name, argument, *receiverless);
                    if !operations.contains(&operation) {
                        operations.push(operation);
                    }
                }
            }
        }
        self.count(operations.len())?;
        for (head, name, argument, receiverless) in operations {
            self.actual_member(
                home,
                &head,
                &name,
                argument.as_ref(),
                receiverless,
            )?;
        }
        Ok(())
    }
    fn actual_member(
        &mut self,
        home: &Origin,
        head: &Type,
        name: &str,
        argument: Option<&Type>,
        receiverless: bool,
    ) -> Result<(), Error> {
        self.meter.work(type_cost(head) + name.len() as u64 + 1)?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, Span::default()))?;
        let cache = self.context.fresh_cache();
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.contract_modules.clone_from(&self.arenas);
        let mut variables = Vec::new();
        head.variables(&mut variables);
        if let Some(argument) = argument {
            argument.variables(&mut variables);
        }
        if let Some(max) = variables.iter().map(|v| v.0).max() {
            for _ in 0..=max {
                query.fresh();
            }
        }
        let rows =
            query.dispatch_rows(super::meaning(head), name, receiverless);
        let mut matches = Vec::new();
        for row in rows {
            let mark = query.state.subst.mark();
            let valid = match (argument, row.argument.as_ref()) {
                (Some(actual), Some(expected)) => {
                    query.state.subst.unify(actual, expected).is_ok()
                }
                (Some(_), None) => false,
                _ => true,
            };
            if valid {
                matches.push((
                    row.selected.applied(&query.state.subst),
                    row.meanings
                        .iter()
                        .map(|ty| query.state.subst.apply(ty))
                        .collect::<Vec<_>>(),
                    query.state.subst.apply(&row.ty),
                ));
            }
            query.state.subst.restore(mark);
        }
        if matches.len() != 1 {
            return Err(invalid(0, Span::default()));
        }
        self.checked
            .extend(cache.expressions.borrow().values().cloned());
        let (selected, arguments, prototype) =
            matches.pop().expect("one checked source row");
        if matches!(selected, Selected::Member { .. } | Selected::Static { .. })
        {
            return Err(invalid(0, Span::default()));
        }
        self.tag(226)?;
        let bindings = core::mem::take(&mut self.bindings);
        self.selected_prototype(
            &empty,
            home,
            &selected,
            &arguments,
            Some(&prototype),
        )?;
        self.bindings = bindings;
        Ok(())
    }
    fn queue_derived(
        &mut self,
        ty: &Type,
        kind: crate::ir::Derived,
        home: &Origin,
    ) -> Result<(), Error> {
        let ty = self.applied(ty, home)?;
        self.meter.work(type_cost(&ty) + self.walked.len() as u64)?;
        if self.walked.contains(&(ty.clone(), kind)) {
            return Ok(());
        }
        self.walked.push((ty.clone(), kind));
        self.meter.nodes(1)?;
        self.pending.push_back(Work::Derived {
            ty,
            kind,
            home: home.clone(),
        });
        Ok(())
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn walk_derived(
        &mut self,
        ty: &Type,
        kind: crate::ir::Derived,
        home: &Origin,
    ) -> Result<(), Error> {
        self.bindings.clear();
        let mut fields = Vec::new();
        match super::meaning(ty) {
            Type::Tuple(parts) => fields.extend(parts.iter().cloned()),
            Type::Array { element, .. } => fields.push((**element).clone()),
            Type::Named { name, arguments } => {
                if let Some(schema) =
                    self.named_contexts.iter().find(|schema| {
                        nominal(&schema.shape.ty).as_ref() == Some(name)
                    })
                {
                    let Type::Named {
                        arguments: parameters,
                        ..
                    } = &schema.shape.ty
                    else {
                        return Err(invalid(0, Span::default()));
                    };
                    let bindings: Vec<_> = parameters
                        .iter()
                        .zip(arguments)
                        .filter_map(|(parameter, argument)| {
                            if let Type::Var(var) = parameter {
                                Some((*var, argument.clone()))
                            } else {
                                None
                            }
                        })
                        .collect();
                    for constructor in &schema.shape.constructors {
                        for field in &constructor.fields {
                            if kind != crate::ir::Derived::Default
                                || field.default.is_none()
                            {
                                fields.push(crate::types::replace(
                                    &field.ty, &bindings,
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        let (name, receiverless) = match kind {
            crate::ir::Derived::Eq => ("eq", false),
            crate::ir::Derived::Cmp => ("cmp", false),
            crate::ir::Derived::Show => ("show", false),
            crate::ir::Derived::Default => ("default", true),
        };
        self.tag(227)?;
        self.checked_type(ty, home)?;
        self.count(fields.len())?;
        for field in fields {
            self.checked_type(&field, home)?;
            if !matches!(super::meaning(&field), Type::Var(_) | Type::Rigid(_))
            {
                let argument = matches!(
                    kind,
                    crate::ir::Derived::Eq | crate::ir::Derived::Cmp
                )
                .then_some(&field);
                self.actual_member(home, &field, name, argument, receiverless)?;
            }
        }
        Ok(())
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one detached contract query, built and read in order"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn foreign_contract(
        &mut self,
        origin: &Origin,
        site: Span,
    ) -> Result<Rc<SourceContract>, Error> {
        let module = self.module(origin).ok_or_else(|| invalid(0, site))?;
        charge_module(module, self.meter)?;
        self.meter.work(
            (module.expressions.len()
                + module.patterns.len()
                + module.types.len()
                + 1) as u64,
        )?;
        let empty = ast::Module::default();
        let resolved = self
            .probes
            .resolved(&empty, self.declarations, self.context)
            .map_err(|()| invalid(0, site))?;
        let cache = self.context.fresh_cache();
        let mut query = Infer::new(
            &empty,
            &resolved,
            self.declarations,
            self.context.files,
            None,
            &[],
            &cache,
        );
        query.capture_contracts = false;
        query.contract_modules.clone_from(&self.arenas);
        if let Origin::File(stem) = origin {
            if !self.checked.iter().any(|c| c.origin == *origin) {
                let checked = super::files::check_file(
                    stem,
                    self.declarations,
                    self.context.files,
                    &cache,
                    &[],
                )
                .ok_or_else(|| invalid(0, site))?;
                if !checked.resolve_errors.is_empty()
                    || !checked.type_errors.is_empty()
                {
                    return Err(invalid(0, site));
                }
                for entry in &module.entries {
                    match entry {
                        Entry::Line(id) => {
                            if let ExprKind::Bind { value, .. } =
                                module.expressions[id.0].kind
                            {
                                self.checked.push(typed::DeclaredExpression {
                                    origin: origin.clone(),
                                    value,
                                    resolved: Rc::clone(&checked.resolved),
                                    typed: Rc::clone(&checked.typed).into(),
                                });
                            }
                        }
                        Entry::Item(ast::Item {
                            kind: ItemKind::Impl { members, .. },
                            ..
                        }) => {
                            for member in members {
                                if let ast::ImplMember::Named {
                                    value: Some(value),
                                    ..
                                } = member
                                {
                                    self.checked.push(
                                        typed::DeclaredExpression {
                                            origin: origin.clone(),
                                            value: *value,
                                            resolved: Rc::clone(
                                                &checked.resolved,
                                            ),
                                            typed: Rc::clone(&checked.typed)
                                                .into(),
                                        },
                                    );
                                }
                            }
                        }
                        Entry::Item(_) => {}
                    }
                }
                self.checked
                    .extend(cache.expressions.borrow().values().cloned());
            }
        }
        if let Some((name, value)) = written_at(module, site) {
            let checked = self
                .checked
                .iter()
                .find(|c| c.origin == *origin && c.value == value)
                .ok_or_else(|| invalid(0, site))?;
            let scheme = checked
                .typed
                .schemes
                .get(&(site.start, site.end))
                .cloned()
                .or_else(|| {
                    checked
                        .typed
                        .frozen
                        .iter()
                        .find(|(key, _)| *key == (site.start, site.end))
                        .map(|(_, local)| local.scheme.clone())
                })
                .ok_or_else(|| invalid(0, site))?;
            return Ok(query.query_original_written(
                origin,
                &name,
                site,
                value,
                &scheme.rehome(origin),
                checked
                    .typed
                    .frozen
                    .iter()
                    .find(|(key, _)| *key == (site.start, site.end))
                    .and_then(|(_, local)| {
                        local.owner.as_ref().map(|ty| ty.rehome(origin))
                    }),
            ));
        }
        let found = module
            .entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Item(ast::Item {
                    kind: ItemKind::Declare { name, ty },
                    ..
                }) if name.span == site => Some((name, *ty, None, None)),
                Entry::Item(ast::Item {
                    kind:
                        ItemKind::Impl {
                            target,
                            claim,
                            members,
                        },
                    ..
                }) => members.iter().find_map(|m| match m {
                    ast::ImplMember::Named {
                        name,
                        annotation: Some(ty),
                        value: None,
                        ..
                    } if name.span == site => {
                        Some((name, *ty, Some(*target), *claim))
                    }
                    _ => None,
                }),
                _ => None,
            })
            .ok_or_else(|| invalid(0, site))?;
        let (name, annotation, target, claim) = found;
        let scope = query.scope(origin).ok_or_else(|| invalid(0, site))?;
        let mut vars = super::lower::Vars::new(super::lower::SelfKind::None);
        let owner = target.map(|target| query.lower(&scope, target, &mut vars));
        if let Some(owner) = &owner {
            vars.self_kind = super::lower::SelfKind::Type(owner.clone());
        }
        let claim = claim.map(|claim| query.lower(&scope, claim, &mut vars));
        let (slots, result, explicit) =
            query.signature(&scope, annotation, &mut vars);
        let self_spot = if owner.is_some() {
            super::contracts::supplied_self_spot(
                &super::last(name),
                &slots,
                explicit,
            )
        } else {
            explicit
        };
        let names: Vec<_> =
            vars.names.iter().map(|(_, ty)| ty.clone()).collect();
        let mut scheme = crate::types::Scheme::mono(
            slots.iter().rev().fold(result, |result, slot| {
                Type::function(slot.ty.clone(), result)
            }),
        );
        scheme.obligations = vars.obligations;
        let source_module = self.arena(origin)?;
        let places = slots
            .iter()
            .map(|slot| crate::admission::Place {
                place: slot.place_kind.clone(),
                ty: slot.ty.clone(),
                default: slot.value.map(|value| SourceExpression {
                    origin: origin.clone(),
                    module: Rc::clone(&source_module),
                    value,
                }),
            })
            .collect();
        Ok(query.finish_source_contract(
            crate::admission::Member {
                origin: origin.clone(),
                owner,
                name: super::last(name),
                declaration: site,
                claim,
                provider: true,
            },
            scheme,
            &names,
            places,
            self_spot,
            None,
        ))
    }
    fn target(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        target: &Target,
    ) -> Result<(), Error> {
        match target {
            Target::Local { site } => {
                if written_at(module, *site).is_some() {
                    self.dependency(home, *site)?;
                } else {
                    let next = self.locals.len();
                    let index = *self.locals.entry(*site).or_insert(next);
                    self.atom(Atom::Local(index))?;
                }
            }
            Target::Value { origin, name } => {
                let origin = if *origin == Origin::This {
                    home
                } else {
                    origin
                };
                if let Some(source) = self.sources.iter().find(|s| {
                    s.member.origin == *origin
                        && s.member.owner.is_none()
                        && s.member.name == *name
                }) {
                    self.dependency(origin, source.member.declaration)?;
                } else if let Some(module) = self.module(origin) {
                    if let Some((site, _)) = binding_named(module, name) {
                        self.dependency(origin, site)?;
                    } else if let Some(site) =
                        module.entries.iter().find_map(|entry| match entry {
                            Entry::Item(ast::Item {
                                kind: ItemKind::Declare { name: n, .. },
                                ..
                            }) if super::last(n) == *name => Some(n.span),
                            _ => None,
                        })
                    {
                        self.dependency(origin, site)?;
                    } else {
                        return Err(invalid(0, module.span));
                    }
                } else {
                    return Err(invalid(0, module.span));
                }
            }
            Target::Constructor { origin, ty, name } => {
                self.tag(181)?;
                self.atom(Atom::Origin(origin.clone()))?;
                self.text(ty)?;
                self.text(name)?;
            }
            Target::Type { origin, name } => {
                self.tag(182)?;
                self.atom(Atom::Origin(origin.clone()))?;
                self.text(name)?;
            }
            Target::Module(origin) => {
                self.tag(183)?;
                self.atom(Atom::Origin(origin.clone()))?;
            }
            Target::Variable(name) => {
                let index = if let Some((_, index)) =
                    self.rigids.iter().find(|(n, _)| n == name)
                {
                    *index
                } else {
                    let index = Var(super::count(
                        self.variables.len() + self.rigids.len(),
                    ));
                    self.rigids.push((name.clone(), index));
                    index
                };
                self.tag(184)?;
                self.count(index.0 as usize)?;
            }
            Target::SelfType => self.tag(185)?,
            Target::Members { head, members } => {
                self.tag(186)?;
                self.target(module, home, head)?;
                self.count(members.len())?;
                for member in members {
                    self.text(member)?;
                }
            }
            Target::TypeMember { ty, member } => {
                self.tag(187)?;
                self.target(module, home, ty)?;
                self.text(member)?;
            }
            Target::Word => self.tag(188)?,
        }
        Ok(())
    }
    fn checked_type(&mut self, ty: &Type, home: &Origin) -> Result<(), Error> {
        fn rigids(ty: &Type, names: &mut Vec<String>) {
            match ty {
                Type::Rigid(name) => {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
                Type::Named { arguments, .. }
                | Type::Sum(arguments)
                | Type::Tuple(arguments)
                | Type::Either(arguments)
                | Type::Both(arguments) => {
                    for part in arguments {
                        rigids(part, names);
                    }
                }
                Type::Not(inner) => rigids(inner, names),
                Type::Limited { name, meaning } => {
                    rigids(name, names);
                    rigids(meaning, names);
                }
                Type::Array { element, length }
                | Type::Function {
                    parameter: element,
                    result: length,
                } => {
                    rigids(element, names);
                    rigids(length, names);
                }
                _ => {}
            }
        }
        let applied = self.applied(ty, home)?;
        let ty = &applied;
        self.meter.work(type_cost(ty))?;
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for variable in variables {
            if !self.variables.iter().any(|(v, _)| *v == variable) {
                let index =
                    Var(super::count(self.variables.len() + self.rigids.len()));
                self.variables.push((variable, index));
            }
        }
        let mut names = Vec::new();
        rigids(ty, &mut names);
        for name in names {
            if !self.rigids.iter().any(|(n, _)| *n == name) {
                let index =
                    Var(super::count(self.variables.len() + self.rigids.len()));
                self.rigids.push((name, index));
            }
        }
        let rigid = self.rigids.clone();
        let variables: Vec<_> = self
            .variables
            .iter()
            .map(|(v, index)| (*v, Type::Var(*index)))
            .collect();
        let ty = crate::types::replace(
            &super::canonical_body_type(ty, &rigid),
            &variables,
        )
        .rehome(home);
        self.atom(Atom::Type(ty.clone()))?;
        self.code_types(&ty, home)
    }
    #[allow(clippy::too_many_lines, reason = "one arm per selection kind")]
    fn selected(
        &mut self,
        _module: &ast::Module,
        home: &Origin,
        selected: &Selected,
    ) -> Result<(), Error> {
        match selected {
            Selected::Value { origin, site }
            | Selected::Declared { origin, site } => {
                self.tag(if matches!(selected, Selected::Value { .. }) {
                    190
                } else {
                    191
                })?;
                let origin = if *origin == Origin::This {
                    home
                } else {
                    origin
                };
                if self
                    .sources
                    .iter()
                    .any(|s| s.member.origin == *origin && s.member.declaration == *site)
                    || self
                        .module(origin)
                        .is_some_and(|m| written_at(m, *site).is_some())
                    || self.module(origin).is_some_and(|m| {
                    m.entries.iter().any(|entry| match entry {
                        Entry::Item(ast::Item {
                            kind: ItemKind::Declare { name, .. },
                            ..
                        }) => name.span == *site,
                        Entry::Item(ast::Item {
                            kind: ItemKind::Impl { members, .. },
                            ..
                        }) => members.iter().any(
                            |m| matches!(m,ast::ImplMember::Named{name,..} if name.span==*site),
                        ),
                        _ => false,
                    })
                }) {
                    self.dependency(origin, *site)?;
                } else {
                    let next = self.locals.len();
                    let index = *self.locals.entry(*site).or_insert(next);
                    self.atom(Atom::Local(index))?;
                }
            }
            Selected::Static { head, name } => {
                self.tag(192)?;
                self.checked_type(head, home)?;
                self.text(name)?;
                let actual = self.applied(head, home)?;
                if actual != head.rehome(home)
                    && !matches!(
                        super::meaning(&actual),
                        Type::Var(_) | Type::Rigid(_)
                    )
                {
                    self.actual_member(home, &actual, name, None, true)?;
                }
            }
            Selected::Field { head, index } => {
                self.tag(193)?;
                self.checked_type(head, home)?;
                self.count(*index)?;
            }
            Selected::Member {
                head,
                name,
                argument,
            } => {
                self.tag(194)?;
                self.checked_type(head, home)?;
                self.text(name)?;
                self.boolean(argument.is_some())?;
                if let Some(argument) = argument {
                    self.checked_type(argument, home)?;
                }
                let actual = self.applied(head, home)?;
                if actual != head.rehome(home)
                    && !matches!(
                        super::meaning(&actual),
                        Type::Var(_) | Type::Rigid(_)
                    )
                {
                    let argument = argument
                        .as_ref()
                        .map(|ty| self.applied(ty, home))
                        .transpose()?;
                    self.actual_member(
                        home,
                        &actual,
                        name,
                        argument.as_ref(),
                        false,
                    )?;
                }
            }
            Selected::Constructor { ty, name } => {
                self.tag(195)?;
                self.checked_type(ty, home)?;
                self.text(name)?;
            }
            Selected::Derived { ty, kind } => {
                self.tag(196)?;
                self.checked_type(ty, home)?;
                self.atom(Atom::Derived(*kind))?;
                self.queue_derived(ty, *kind, home)?;
            }
        }
        Ok(())
    }
    fn default(
        &mut self,
        default: &typed::DefaultValue,
        home: &Origin,
        module: &Rc<ast::Module>,
    ) -> Result<(), Error> {
        match default {
            typed::DefaultValue::Record { ty, fields } => {
                self.tag(200)?;
                self.checked_type(ty, home)?;
                self.count(fields.len())?;
                for (_, ty, default) in fields {
                    self.checked_type(ty, home)?;
                    self.default(default, home, module)?;
                }
            }
            typed::DefaultValue::Array { ty, element } => {
                self.tag(201)?;
                self.checked_type(ty, home)?;
                self.default(element, home, module)?;
            }
            typed::DefaultValue::Type(ty) => {
                self.tag(202)?;
                self.checked_type(ty, home)?;
            }
            typed::DefaultValue::Declared { origin, value } => {
                self.tag(203)?;
                let origin = if *origin == Origin::This {
                    home
                } else {
                    origin
                };
                let owned = self.arena(origin)?;
                self.code(&SourceExpression {
                    origin: origin.clone(),
                    module: owned,
                    value: *value,
                })?;
            }
            typed::DefaultValue::Expression(expression) => {
                self.tag(204)?;
                let origin = if expression.origin == Origin::This {
                    home
                } else {
                    &expression.origin
                };
                let owned = self.arena(origin)?;
                self.checked_code(&owned, origin, expression)?;
            }
            typed::DefaultValue::Prepared {
                contract,
                selected,
                meanings,
                ty,
            } => {
                self.tag(205)?;
                self.selected_prototype(
                    module,
                    home,
                    selected,
                    meanings,
                    Some(ty),
                )?;
                self.checked_type(ty, home)?;
                self.count(meanings.len())?;
                for ty in meanings {
                    self.checked_type(ty, home)?;
                }
                if let Some(contract) = contract {
                    self.dependency(
                        &contract.source.member.origin,
                        contract.source.member.declaration,
                    )?;
                    self.instance(
                        &contract.source.member.origin,
                        contract.source.member.declaration,
                        &contract.meanings,
                        home,
                    )?;
                }
            }
        }
        Ok(())
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one projection per typed decision table, in a fixed order"
    )]
    fn decisions(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        typed: &typed::Typed,
        span: Span,
    ) -> Result<(), Error> {
        let key = (span.start, span.end);
        self.boolean(typed.selected.contains_key(&key))?;
        if let Some(selected) = typed.selected.get(&key) {
            self.selected_prototype(
                module,
                home,
                selected,
                typed.meaning_arguments.get(&key).map_or(&[], Vec::as_slice),
                typed.callee_types.get(&key),
            )?;
        }
        if let Some(accesses) = typed.accesses.get(&key) {
            self.count(accesses.len())?;
            for access in accesses {
                self.selected_prototype(
                    module,
                    home,
                    &access.selected,
                    &access.meanings,
                    Some(&access.callee),
                )?;
                self.checked_type(&access.head, home)?;
                self.checked_type(&access.callee, home)?;
                self.checked_type(&access.result, home)?;
                for meaning in &access.meanings {
                    self.checked_type(meaning, home)?;
                }
            }
        } else {
            self.count(0)?;
        }
        if let Some(bound) = typed.bound.get(&key) {
            self.boolean(true)?;
            self.count(bound.spots.len())?;
            for (_, ty) in &bound.spots {
                self.checked_type(ty, home)?;
            }
            self.count(bound.supplies.len())?;
            for (index, supply) in &bound.supplies {
                self.count(*index)?;
                self.tag(match supply {
                    typed::Supply::Expression(_) => 210,
                    typed::Supply::Flag(_) => 211,
                    typed::Supply::Pipe(_) => 212,
                    typed::Supply::Head(_) => 213,
                    typed::Supply::Element(_) => 214,
                })?;
            }
            self.count(bound.open.len())?;
            for index in &bound.open {
                self.count(*index)?;
            }
            self.count(bound.defaults.len())?;
            for (index, default) in &bound.defaults {
                let owned = self.arena(home)?;
                self.count(*index)?;
                self.default(default, home, &owned)?;
            }
            self.count(bound.applied.len())?;
            for (ty, _) in &bound.applied {
                self.checked_type(ty, home)?;
            }
        } else {
            self.boolean(false)?;
        }
        self.count(typed.meaning_arguments.get(&key).map_or(0, Vec::len))?;
        if let Some(meanings) = typed.meaning_arguments.get(&key) {
            for meaning in meanings {
                self.checked_type(meaning, home)?;
            }
        }
        self.boolean(typed.callee_types.contains_key(&key))?;
        if let Some(ty) = typed.callee_types.get(&key) {
            self.checked_type(ty, home)?;
        }
        self.boolean(typed.modes.contains_key(&key))?;
        if let Some(mode) = typed.modes.get(&key) {
            self.atom(Atom::Mode(*mode))?;
        }
        self.boolean(typed.rebuilds.contains_key(&key))?;
        if let Some(rebuild) = typed.rebuilds.get(&key) {
            self.atom(Atom::Rebuild(*rebuild))?;
        }
        self.boolean(typed.rebuild_types.contains_key(&key))?;
        if let Some(ty) = typed.rebuild_types.get(&key) {
            self.checked_type(ty, home)?;
        }
        self.boolean(typed.conversions.contains_key(&key))?;
        if let Some(conversion) = typed.conversions.get(&key) {
            self.atom(Atom::Conversion(conversion.mode))?;
            for ty in [
                &conversion.from,
                &conversion.to,
                &conversion.parameter,
                &conversion.result,
            ] {
                self.checked_type(ty, home)?;
            }
        }
        self.boolean(typed.constructor_fields.contains_key(&key))?;
        if let Some(fields) = typed.constructor_fields.get(&key) {
            self.count(fields.len())?;
            for index in fields {
                self.count(*index)?;
            }
        }
        self.boolean(typed.derived_defaults.contains_key(&key))?;
        if let Some(default) = typed.derived_defaults.get(&key) {
            let owned = self.arena(home)?;
            self.default(default, home, &owned)?;
        }
        let uses: Vec<_> = typed
            .host_uses
            .iter()
            .filter(|(site, _)| site.span() == span)
            .collect();
        self.count(uses.len())?;
        for (site, usage) in uses {
            let (kind, index) = match site {
                crate::admission::UseSite::Callee(_) => (0, 0),
                crate::admission::UseSite::Access(_, index) => (1, *index),
                crate::admission::UseSite::Pattern(_) => (2, 0),
                crate::admission::UseSite::Cast(_) => (3, 0),
                crate::admission::UseSite::Member(_, index) => (4, *index),
                crate::admission::UseSite::Default(_, index) => (5, *index),
            };
            self.tag(kind)?;
            self.count(index)?;
            self.dependency(
                &usage.source.member.origin,
                usage.source.member.declaration,
            )?;
            self.instance(
                &usage.source.member.origin,
                usage.source.member.declaration,
                &usage.meanings,
                home,
            )?;
            self.checked_type(&usage.callable, home)?;
            self.count(usage.meanings.len())?;
            for ty in &usage.meanings {
                self.checked_type(ty, home)?;
            }
            self.boolean(usage.receiver.is_some())?;
            if let Some(ty) = &usage.receiver {
                self.checked_type(ty, home)?;
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_lines, reason = "one arm per expression kind")]
    fn expr(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        resolved: &Resolved,
        typed: Option<&typed::Typed>,
        id: ExprId,
    ) -> Result<(), Error> {
        self.meter.work(1)?;
        let expression =
            module.expr(id).ok_or_else(|| invalid(0, module.span))?;
        if let Some(typed) = typed {
            self.boolean(typed.expr(id).is_some())?;
            if let Some(ty) = typed.expr(id) {
                self.checked_type(ty, home)?;
            }
            self.decisions(module, home, typed, expression.span)?;
            if let Some(cast) = typed.casts.get(id.0).and_then(Option::as_ref) {
                self.boolean(true)?;
                self.atom(Atom::Cast(cast.row))?;
                self.checked_type(&cast.from, home)?;
                self.checked_type(&cast.to, home)?;
                if let Some(operation) = &cast.operation {
                    self.selected_prototype(
                        module,
                        home,
                        &operation.selected,
                        &operation.meanings,
                        Some(&operation.ty),
                    )?;
                    self.checked_type(&operation.ty, home)?;
                    self.count(operation.self_slot)?;
                    for meaning in &operation.meanings {
                        self.checked_type(meaning, home)?;
                    }
                }
            } else {
                self.boolean(false)?;
            }
        }
        match &expression.kind {
            ExprKind::Literal(literal) => {
                self.tag(1)?;
                self.atom(Atom::Literal(literal.clone()))?;
            }
            ExprKind::Name(name) | ExprKind::Selector(name) => {
                self.tag(if matches!(expression.kind, ExprKind::Name(_)) {
                    2
                } else {
                    3
                })?;
                if let Some(target) = resolved.expr(id) {
                    self.target(module, home, target)?;
                    if *target == Target::Word {
                        for part in &name.segments {
                            self.text(part)?;
                        }
                    }
                } else {
                    self.tag(0)?;
                    self.count(name.segments.len())?;
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
            }
            ExprKind::Word(word) | ExprKind::Path(word) => {
                self.tag(if matches!(expression.kind, ExprKind::Word(_)) {
                    4
                } else {
                    5
                })?;
                self.text(word)?;
            }
            ExprKind::Group(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids)
            | ExprKind::Block(ids) => {
                self.tag(match expression.kind {
                    ExprKind::Group(_) => 6,
                    ExprKind::Tuple(_) => 7,
                    ExprKind::List(_) => 8,
                    _ => 9,
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.expr(module, home, resolved, typed, *id)?;
                }
            }
            ExprKind::Outcome { good, payload } => {
                self.tag(10)?;
                self.boolean(*good)?;
                self.boolean(payload.is_some())?;
                if let Some(id) = payload {
                    self.expr(module, home, resolved, typed, *id)?;
                }
            }
            ExprKind::Instance { name, arguments } => {
                self.tag(11)?;
                if let Some(target) = resolved.expr(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.count(arguments.len())?;
                for id in arguments {
                    self.syntax_type(module, home, resolved, *id)?;
                }
            }
            ExprKind::Record { name, fields } => {
                self.tag(12)?;
                if let Some(target) = resolved.expr(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.count(fields.len())?;
                for field in fields {
                    self.text(&super::last(&field.name))?;
                    self.expr(module, home, resolved, typed, field.value)?;
                }
            }
            ExprKind::Call {
                callee,
                arguments,
                style,
            } => {
                self.tag(13)?;
                self.atom(Atom::Call(*style))?;
                self.expr(module, home, resolved, typed, *callee)?;
                self.count(arguments.len())?;
                for argument in arguments {
                    match &argument.kind {
                        ast::ArgumentKind::Positional(id) => {
                            self.tag(0)?;
                            self.expr(module, home, resolved, typed, *id)?;
                        }
                        ast::ArgumentKind::Flag { name, value } => {
                            self.tag(1)?;
                            self.text(name)?;
                            self.boolean(value.is_some())?;
                            if let Some(id) = value {
                                self.expr(module, home, resolved, typed, *id)?;
                            }
                        }
                    }
                }
            }
            ExprKind::Field { value, field } => {
                self.tag(14)?;
                self.expr(module, home, resolved, typed, *value)?;
                self.text(&super::last(field))?;
            }
            ExprKind::Not { operator, value } => {
                self.tag(15)?;
                if let Some(typed) = typed {
                    self.decisions(module, home, typed, *operator)?;
                }
                self.expr(module, home, resolved, typed, *value)?;
            }
            ExprKind::Binary {
                op,
                operator,
                left,
                right,
            } => {
                self.tag(16)?;
                self.atom(Atom::Binary(*op))?;
                if let Some(typed) = typed {
                    self.decisions(module, home, typed, *operator)?;
                }
                self.expr(module, home, resolved, typed, *left)?;
                self.expr(module, home, resolved, typed, *right)?;
            }
            ExprKind::Pipe {
                op, left, right, ..
            } => {
                self.tag(17)?;
                self.atom(Atom::Pipe(*op))?;
                self.expr(module, home, resolved, typed, *left)?;
                self.expr(module, home, resolved, typed, *right)?;
            }
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } => {
                self.tag(18)?;
                self.pattern(module, home, resolved, typed, *pattern)?;
                self.boolean(annotation.is_some())?;
                if let Some(id) = annotation {
                    self.syntax_type(module, home, resolved, *id)?;
                }
                self.expr(module, home, resolved, typed, *value)?;
            }
            ExprKind::With { key, value, body } => {
                self.tag(19)?;
                self.text(&super::last(key))?;
                self.expr(module, home, resolved, typed, *value)?;
                self.expr(module, home, resolved, typed, *body)?;
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.tag(20)?;
                self.expr(module, home, resolved, typed, *condition)?;
                self.expr(module, home, resolved, typed, *then_body)?;
                self.boolean(else_body.is_some())?;
                if let Some(id) = else_body {
                    self.expr(module, home, resolved, typed, *id)?;
                }
            }
            ExprKind::Arms(arms) => {
                self.tag(21)?;
                self.count(arms.len())?;
                for arm in arms {
                    self.count(arm.patterns.len())?;
                    for id in &arm.patterns {
                        self.pattern(module, home, resolved, typed, *id)?;
                    }
                    self.boolean(arm.guard.is_some())?;
                    if let Some(id) = arm.guard {
                        self.expr(module, home, resolved, typed, id)?;
                    }
                    self.expr(module, home, resolved, typed, arm.body)?;
                }
            }
        }
        Ok(())
    }
    #[allow(clippy::too_many_lines, reason = "one arm per pattern kind")]
    fn pattern(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        resolved: &Resolved,
        typed: Option<&typed::Typed>,
        id: PatternId,
    ) -> Result<(), Error> {
        let p = module.pattern(id).ok_or_else(|| invalid(0, module.span))?;
        if let Some(typed) = typed {
            self.boolean(typed.pattern(id).is_some())?;
            if let Some(ty) = typed.pattern(id) {
                self.checked_type(ty, home)?;
            }
            self.decisions(module, home, typed, p.span)?;
            self.boolean(typed.pattern_equals.contains_key(&id.0))?;
            if let Some(comparison) = typed.pattern_equals.get(&id.0) {
                self.selected_prototype(
                    module,
                    home,
                    &comparison.selected,
                    &comparison.meanings,
                    Some(&comparison.ty),
                )?;
                self.checked_type(&comparison.ty, home)?;
                self.count(comparison.self_slot)?;
                self.count(comparison.meanings.len())?;
                for ty in &comparison.meanings {
                    self.checked_type(ty, home)?;
                }
            }
        }
        match &p.kind {
            PatternKind::Wildcard => self.tag(30)?,
            PatternKind::Name(name) => {
                self.tag(31)?;
                let next = self.locals.len();
                let index = *self.locals.entry(name.span).or_insert(next);
                self.count(index)?;
            }
            PatternKind::Literal(literal) => {
                self.tag(32)?;
                self.atom(Atom::Literal(literal.clone()))?;
            }
            PatternKind::Constructor { name, payload } => {
                self.tag(33)?;
                if let Some(target) = resolved.pattern(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.pattern(module, home, resolved, typed, *payload)?;
            }
            PatternKind::Default { name, value } => {
                self.tag(34)?;
                self.expr(module, home, resolved, typed, *value)?;
                let next = self.locals.len();
                let index = *self.locals.entry(name.span).or_insert(next);
                self.count(index)?;
            }
            PatternKind::Group(id) => {
                self.tag(35)?;
                self.pattern(module, home, resolved, typed, *id)?;
            }
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                self.tag(if matches!(p.kind, PatternKind::Tuple(_)) {
                    36
                } else {
                    37
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.pattern(module, home, resolved, typed, *id)?;
                }
            }
            PatternKind::Outcome { good, payload } => {
                self.tag(38)?;
                self.boolean(*good)?;
                self.boolean(payload.is_some())?;
                if let Some(id) = payload {
                    self.pattern(module, home, resolved, typed, *id)?;
                }
            }
            PatternKind::Record { name, fields, rest } => {
                self.tag(39)?;
                if let Some(target) = resolved.pattern(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.boolean(rest.is_some())?;
                self.count(fields.len())?;
                for field in fields {
                    self.text(&super::last(&field.name))?;
                    self.boolean(field.pattern.is_some())?;
                    if let Some(id) = field.pattern {
                        self.pattern(module, home, resolved, typed, id)?;
                    } else {
                        let next = self.locals.len();
                        let index =
                            *self.locals.entry(field.name.span).or_insert(next);
                        self.count(index)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn syntax_type(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        resolved: &Resolved,
        id: TypeId,
    ) -> Result<(), Error> {
        let ty = module.ty(id).ok_or_else(|| invalid(0, module.span))?;
        match &ty.kind {
            TypeKind::Unit => self.tag(40)?,
            TypeKind::Named { name, arguments } => {
                self.tag(41)?;
                if let Some(target) = resolved.ty(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.count(arguments.len())?;
                for id in arguments {
                    self.syntax_type(module, home, resolved, *id)?;
                }
            }
            TypeKind::Number(number) => {
                self.tag(42)?;
                self.source_type(&Type::Number(number.clone()))?;
            }
            TypeKind::Sum(ids)
            | TypeKind::Tuple(ids)
            | TypeKind::Either(ids)
            | TypeKind::Both(ids) => {
                self.tag(match ty.kind {
                    TypeKind::Sum(_) => 43,
                    TypeKind::Tuple(_) => 44,
                    TypeKind::Either(_) => 45,
                    _ => 46,
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.syntax_type(module, home, resolved, *id)?;
                }
            }
            TypeKind::Not(id) => {
                self.tag(47)?;
                self.syntax_type(module, home, resolved, *id)?;
            }
            TypeKind::Array { element, length } => {
                self.tag(48)?;
                self.syntax_type(module, home, resolved, *element)?;
                self.syntax_type(module, home, resolved, *length)?;
            }
            TypeKind::Function { parameter, result } => {
                self.tag(49)?;
                self.syntax_type(module, home, resolved, *parameter)?;
                self.syntax_type(module, home, resolved, *result)?;
            }
            TypeKind::Qualified { constraints, ty } => {
                self.tag(50)?;
                self.count(constraints.len())?;
                for constraint in constraints {
                    match &constraint.kind {
                        ast::ConstraintKind::Named { class, variable } => {
                            self.tag(0)?;
                            self.syntax_type(module, home, resolved, *class)?;
                            self.target(
                                module,
                                home,
                                &Target::Variable(super::last(variable)),
                            )?;
                        }
                        ast::ConstraintKind::Member { member, ty } => {
                            self.tag(1)?;
                            self.target(
                                module,
                                home,
                                &Target::Variable(
                                    member
                                        .segments
                                        .first()
                                        .cloned()
                                        .unwrap_or_default(),
                                ),
                            )?;
                            for part in member.segments.iter().skip(1) {
                                self.text(part)?;
                            }
                            self.syntax_type(module, home, resolved, *ty)?;
                        }
                    }
                }
                self.syntax_type(module, home, resolved, *ty)?;
            }
            TypeKind::Labeled { name, ty, default } => {
                self.tag(51)?;
                self.text(&super::last(name))?;
                self.syntax_type(module, home, resolved, *ty)?;
                self.boolean(default.is_some())?;
                if let Some(id) = default {
                    self.expr(module, home, resolved, None, *id)?;
                }
            }
        }
        Ok(())
    }
}

fn type_cost(ty: &Type) -> u64 {
    1 + match ty {
        Type::Named { name, arguments } => {
            name.name.len() as u64
                + arguments.iter().map(type_cost).sum::<u64>()
        }
        Type::Rigid(name) => name.len() as u64,
        Type::Number(number) => number.bit_length() as u64,
        Type::Sum(parts)
        | Type::Tuple(parts)
        | Type::Either(parts)
        | Type::Both(parts) => parts.iter().map(type_cost).sum(),
        Type::Not(inner) => type_cost(inner),
        Type::Limited { name, meaning } => type_cost(name) + type_cost(meaning),
        Type::Array { element, length }
        | Type::Function {
            parameter: element,
            result: length,
        } => type_cost(element) + type_cost(length),
        _ => 0,
    }
}
fn written_at(module: &ast::Module, site: Span) -> Option<(String, ExprId)> {
    module.entries.iter().find_map(|entry| match entry {
        Entry::Line(id) => match &module.expr(*id)?.kind {
            ExprKind::Bind { pattern, value, .. }
                if module.pattern(*pattern)?.span == site =>
            {
                match &module.pattern(*pattern)?.kind {
                    PatternKind::Name(name) => {
                        Some((super::last(name), *value))
                    }
                    _ => None,
                }
            }
            _ => None,
        },
        Entry::Item(ast::Item {
            kind: ItemKind::Impl { members, .. },
            ..
        }) => members.iter().find_map(|m| match m {
            ast::ImplMember::Named {
                name,
                value: Some(value),
                ..
            } if name.span == site => Some((super::last(name), *value)),
            _ => None,
        }),
        Entry::Item(_) => None,
    })
}
fn binding_named(module: &ast::Module, name: &str) -> Option<(Span, ExprId)> {
    module.entries.iter().find_map(|entry| {
        let Entry::Line(id) = entry else { return None };
        let ExprKind::Bind { pattern, value, .. } = module.expr(*id)?.kind
        else {
            return None;
        };
        let p = module.pattern(pattern)?;
        let PatternKind::Name(n) = &p.kind else {
            return None;
        };
        (super::last(n) == name).then_some((p.span, value))
    })
}
#[allow(
    clippy::too_many_lines,
    reason = "one search over the declaration scopes of a code site"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn code_scope(
    module: &ast::Module,
    value: ExprId,
) -> (Vec<(String, Span)>, Option<String>) {
    fn signature(
        module: &ast::Module,
        id: TypeId,
        value: ExprId,
    ) -> Option<Vec<(String, Span)>> {
        let mut earlier = Vec::new();
        let mut id = id;
        loop {
            match &module.ty(id)?.kind {
                TypeKind::Qualified { ty, .. } => id = *ty,
                TypeKind::Function { parameter, result } => {
                    if let TypeKind::Labeled { name, default, .. } =
                        &module.ty(*parameter)?.kind
                    {
                        if *default == Some(value) {
                            return Some(earlier);
                        }
                        earlier.push((super::last(name), name.span));
                    }
                    id = *result;
                }
                _ => return None,
            }
        }
    }
    if let Some(scope) = resolve::declared_pattern_scope(module, value) {
        return (scope, None);
    }
    for entry in &module.entries {
        if let Entry::Line(id) = entry {
            if let Some(ast::Expr {
                kind:
                    ExprKind::Bind {
                        annotation: Some(ty),
                        ..
                    },
                ..
            }) = module.expr(*id)
            {
                if let Some(scope) = signature(module, *ty, value) {
                    return (scope, None);
                }
            }
        }
        if let Entry::Item(item) = entry {
            match &item.kind {
                ItemKind::Declare { ty, .. } => {
                    if let Some(scope) = signature(module, *ty, value) {
                        return (scope, None);
                    }
                }
                ItemKind::Impl {
                    target, members, ..
                } => {
                    for member in members {
                        if let ast::ImplMember::Named {
                            annotation: Some(ty),
                            ..
                        } = member
                        {
                            if let Some(scope) = signature(module, *ty, value) {
                                return (
                                    scope,
                                    super::lower::named(module, *target),
                                );
                            }
                        }
                    }
                }
                ItemKind::Type {
                    name,
                    members,
                    limits,
                    ..
                } => {
                    if limits
                        .iter()
                        .any(|l| matches!(l,ast::Limit::Test(id) if *id==value))
                    {
                        return (
                            vec![(String::from("self"), name.span)],
                            Some(super::last(name)),
                        );
                    }
                    let mut earlier = Vec::new();
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                if field.default == Some(value) {
                                    return (earlier, Some(super::last(name)));
                                }
                                earlier.push((
                                    super::last(&field.name),
                                    field.name.span,
                                ));
                            }
                            ast::Member::Constructor { fields, .. } => {
                                let mut earlier = Vec::new();
                                for field in fields {
                                    if field.default == Some(value) {
                                        return (
                                            earlier,
                                            Some(super::last(name)),
                                        );
                                    }
                                    earlier.push((
                                        super::last(&field.name),
                                        field.name.span,
                                    ));
                                }
                            }
                        }
                    }
                }
                ItemKind::Use { .. } => {}
            }
        }
    }
    (Vec::new(), None)
}

fn is_written_body(module: &ast::Module, value: ExprId) -> bool {
    module.entries.iter().any(|entry|match entry{Entry::Line(id)=>matches!(module.expr(*id).map(|e|&e.kind),Some(ExprKind::Bind{value:body,..}) if *body==value),Entry::Item(ast::Item{kind:ItemKind::Impl{members,..},..})=>members.iter().any(|m|matches!(m,ast::ImplMember::Named{value:Some(body),..} if *body==value)),Entry::Item(_)=>false})
}

#[cfg(test)]
mod interface_projection_tests {
    use super::*;
    #[test]
    fn shifted_default_has_identical_projection() {
        let mut a = Declarations::new();
        a.module("host", "pub f: (value: Integer = 10) -> Integer")
            .unwrap();
        let mut b = Declarations::new();
        b.module(
            "host",
            "## shifted\npub other: String\npub f: (value: Integer = 10) -> Integer",
        )
        .unwrap();
        let a = check(&a, &[], Limits::default()).unwrap();
        let b = check(&b, &[], Limits::default()).unwrap();
        let a = a.projections[0].atoms.get();
        let b = b.projections[1].atoms.get();
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            assert_eq!(
                x,
                y,
                "projection position {i}; prior A {:?}; prior B {:?}",
                &a[i.saturating_sub(12)..i],
                &b[i.saturating_sub(12)..i]
            );
        }
        assert_eq!(a.len(), b.len());
    }
}

const fn origin_cost(origin: &Origin) -> u64 {
    1 + match origin {
        Origin::Host(name) | Origin::File(name) => name.len() as u64,
        _ => 0,
    }
}
fn identity_cost(identity: &Identity) -> u64 {
    origin_cost(&identity.origin)
        + identity.name.len() as u64
        + identity.owner.as_ref().map_or(0, |name| {
            origin_cost(&name.origin) + name.name.len() as u64
        })
        + identity.claim.as_ref().map_or(0, type_cost)
        + type_cost(&identity.shape)
        + identity.owner_shape.as_ref().map_or(0, type_cost)
}
fn literal_cost(literal: &ast::Literal) -> u64 {
    1 + match literal {
        ast::Literal::Int { magnitude, .. } => magnitude.bit_length() as u64,
        ast::Literal::Float(text) | ast::Literal::Str { value: text, .. } => {
            text.len() as u64
        }
        ast::Literal::Affixed(a) => {
            a.prefix.len() as u64
                + a.suffix.len() as u64
                + match &a.form {
                    crate::token::Written::Float(text)
                    | crate::token::Written::Digits { digits: text, .. } => {
                        text.len() as u64
                    }
                    crate::token::Written::Text { value, .. } => {
                        value.len() as u64
                    }
                    crate::token::Written::Int { .. } => 1,
                }
        }
        ast::Literal::Unit => 1,
    }
}
fn atom_cost(atom: &Atom) -> u64 {
    1 + match atom {
        Atom::Text(text) => text.len() as u64,
        Atom::Literal(literal) => literal_cost(literal),
        Atom::Type(ty) => type_cost(ty),
        Atom::Global(identity) => identity_cost(identity),
        Atom::Origin(origin) => origin_cost(origin),
        Atom::Bounds(bounds) => bounds.iter().map(type_cost).sum(),
        Atom::Obligations(obligations) => {
            obligations.iter().map(obligation_cost).sum()
        }
        _ => 0,
    }
}

fn obligation_cost(obligation: &Obligation) -> u64 {
    match obligation {
        Obligation::Claim { head, class, .. } => {
            1 + type_cost(head) + type_cost(class)
        }
        Obligation::Member { head, name, ty, .. } => {
            1 + type_cost(head) + name.len() as u64 + type_cost(ty)
        }
    }
}

fn charge_metadata(
    namespace: &crate::decl::Namespace,
    meter: &mut Meter,
) -> Result<(), Error> {
    meter.work(namespace.name.len() as u64)?;
    // Collection checks duplicate names quadratically; precharge before rebuilding.
    let entries = namespace.module.entries.len() as u64;
    let width = entries
        .checked_add(namespace.module.types.len() as u64)
        .and_then(|n| n.checked_add(namespace.module.patterns.len() as u64))
        .and_then(|n| n.checked_add(1));
    let cost = width.and_then(|n| entries.checked_mul(n)).ok_or(
        Error::LimitExceeded {
            bound: crate::admission::Bound::Work,
        },
    )?;
    meter.work(cost)?;
    for table in [&namespace.types, &namespace.values] {
        let count = table.len() as u64;
        meter.work(count.checked_mul(count).ok_or(
            Error::LimitExceeded {
                bound: crate::admission::Bound::Work,
            },
        )?)?;
        for declaration in table {
            meter.work(declaration.name.len() as u64)?;
            match &declaration.kind {
                Kind::Type { constructors, .. } => {
                    meter.work(constructors.len() as u64)?;
                    for name in constructors {
                        meter.work(name.len() as u64)?;
                    }
                }
                Kind::Function { spots, .. } => {
                    meter.work(spots.len() as u64)?;
                    for spot in spots {
                        meter
                            .work(spot.name.as_ref().map_or(0, String::len)
                                as u64)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn charge_name(name: &ast::Name, meter: &mut Meter) -> Result<(), Error> {
    meter.work(1)?;
    if name.segments.is_empty() {
        return Err(invalid(0, name.span));
    }
    meter.work(name.segments.len() as u64)?;
    for part in &name.segments {
        meter.work(part.len() as u64 + 1)?;
        if part.is_empty() {
            return Err(invalid(0, name.span));
        }
    }
    Ok(())
}
fn charge_doc(
    doc: Option<&crate::documentation::Text>,
    meter: &mut Meter,
) -> Result<(), Error> {
    if let Some(doc) = doc {
        meter.nodes(doc.lines.len())?;
        meter.work(doc.text.len() as u64)?;
    }
    Ok(())
}
fn charge_field(field: &ast::Field, meter: &mut Meter) -> Result<(), Error> {
    charge_name(&field.name, meter)?;
    charge_doc(field.doc.as_ref(), meter)
}
fn charge_arm(arm: &ast::Arm, meter: &mut Meter) -> Result<(), Error> {
    meter.work(arm.patterns.len() as u64)?;
    meter.work(arm.documentation.len() as u64)?;
    for doc in &arm.documentation {
        charge_doc(Some(&doc.text), meter)?;
        if let crate::documentation::ParameterTarget::Named(name) = &doc.target
        {
            meter.work(name.len() as u64)?;
        }
    }
    Ok(())
}
// Charge each arena/list slot before visiting it, plus copied bytes; duplicates count.
#[allow(
    clippy::too_many_lines,
    reason = "one charge per arena slot, in a fixed order"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn charge_module(module: &ast::Module, meter: &mut Meter) -> Result<(), Error> {
    meter.nodes(module.comments.len())?;
    charge_doc(module.doc.as_ref(), meter)?;
    meter.work(module.expressions.len() as u64)?;
    for expr in &module.expressions {
        match &expr.kind {
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids) => {
                meter.work(ids.len() as u64)?;
            }
            ExprKind::Instance { name, arguments } => {
                meter.work(arguments.len() as u64)?;
                charge_name(name, meter)?;
            }
            ExprKind::Literal(literal) => meter.work(literal_cost(literal))?,
            ExprKind::Name(name)
            | ExprKind::Selector(name)
            | ExprKind::With { key: name, .. } => charge_name(name, meter)?,
            ExprKind::Record { name, fields } => {
                charge_name(name, meter)?;
                meter.work(fields.len() as u64)?;
                for field in fields {
                    charge_name(&field.name, meter)?;
                }
            }
            ExprKind::Field { field, .. } => charge_name(field, meter)?,
            ExprKind::Word(text) | ExprKind::Path(text) => {
                meter.work(text.len() as u64)?;
            }
            ExprKind::Call { arguments, .. } => {
                meter.work(arguments.len() as u64)?;
                for arg in arguments {
                    if let ast::ArgumentKind::Flag { name, .. } = &arg.kind {
                        meter.work(name.len() as u64)?;
                    }
                }
            }
            ExprKind::Bind { doc, .. } => charge_doc(doc.as_ref(), meter)?,
            ExprKind::Arms(arms) => {
                meter.work(arms.len() as u64)?;
                for arm in arms {
                    charge_arm(arm, meter)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.patterns.len() as u64)?;
    for pattern in &module.patterns {
        match &pattern.kind {
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                meter.work(ids.len() as u64)?;
            }
            PatternKind::Name(name)
            | PatternKind::Constructor { name, .. }
            | PatternKind::Default { name, .. } => charge_name(name, meter)?,
            PatternKind::Literal(literal) => {
                meter.work(literal_cost(literal))?;
            }
            PatternKind::Record { name, fields, .. } => {
                charge_name(name, meter)?;
                meter.work(fields.len() as u64)?;
                for field in fields {
                    charge_name(&field.name, meter)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.types.len() as u64)?;
    for ty in &module.types {
        match &ty.kind {
            TypeKind::Sum(ids)
            | TypeKind::Tuple(ids)
            | TypeKind::Both(ids)
            | TypeKind::Either(ids) => {
                meter.work(ids.len() as u64)?;
            }
            TypeKind::Named { name, arguments } => {
                meter.work(arguments.len() as u64)?;
                charge_name(name, meter)?;
            }
            TypeKind::Labeled { name, .. } => charge_name(name, meter)?,
            TypeKind::Number(number) => {
                meter.work(number.bit_length() as u64)?;
            }
            TypeKind::Qualified { constraints, .. } => {
                meter.work(constraints.len() as u64)?;
                for constraint in constraints {
                    match &constraint.kind {
                        ast::ConstraintKind::Named { variable, .. } => {
                            charge_name(variable, meter)?;
                        }
                        ast::ConstraintKind::Member { member, .. } => {
                            charge_name(member, meter)?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    meter.work(module.entries.len() as u64)?;
    for entry in &module.entries {
        if let Entry::Item(item) = entry {
            charge_doc(item.doc.as_ref(), meter)?;
            match &item.kind {
                ItemKind::Use { names } => {
                    meter.work(names.len() as u64)?;
                    for name in names {
                        meter.work(name.parts.len() as u64)?;
                        meter.work(name.segments.len() as u64)?;
                        for part in &name.segments {
                            meter.work(part.len() as u64)?;
                        }
                        if let Some(alias) = &name.alias {
                            charge_name(alias, meter)?;
                        }
                    }
                }
                ItemKind::Declare { name, .. } => charge_name(name, meter)?,
                ItemKind::Type {
                    name,
                    parameters,
                    members,
                    limits,
                    ..
                } => {
                    charge_name(name, meter)?;
                    meter.work(parameters.len() as u64)?;
                    for p in parameters {
                        charge_name(&p.name, meter)?;
                    }
                    meter.work(members.as_ref().map_or(0, Vec::len) as u64)?;
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                charge_field(field, meter)?;
                            }
                            ast::Member::Constructor {
                                name,
                                fields,
                                doc,
                                ..
                            } => {
                                charge_name(name, meter)?;
                                charge_doc(doc.as_ref(), meter)?;
                                meter.work(fields.len() as u64)?;
                                for field in fields {
                                    charge_field(field, meter)?;
                                }
                            }
                        }
                    }
                    meter.work(limits.len() as u64)?;
                    for limit in limits {
                        if let ast::Limit::Member { name, .. } = limit {
                            charge_name(name, meter)?;
                        }
                    }
                }
                ItemKind::Impl { members, .. } => {
                    meter.work(members.len() as u64)?;
                    for member in members {
                        match member {
                            ast::ImplMember::Named { name, doc, .. } => {
                                charge_name(name, meter)?;
                                charge_doc(doc.as_ref(), meter)?;
                            }
                            ast::ImplMember::Constructor { arm, doc } => {
                                charge_arm(arm, meter)?;
                                charge_doc(doc.as_ref(), meter)?;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn source_available(
    source: &SourceContract,
    declarations: &Declarations,
) -> bool {
    if source.member.origin == Origin::Commands {
        return true;
    }
    let module = match &source.member.origin {
        Origin::Host(name) => declarations.get_module(name).map(|n| &n.module),
        _ => None,
    };
    let Some(module) = module else { return false };
    module
        .entries
        .iter()
        .find_map(|entry| match entry {
            Entry::Item(item) => match &item.kind {
                ItemKind::Declare { name, .. }
                    if name.span == source.member.declaration =>
                {
                    Some(item.public)
                }
                ItemKind::Impl { members, claim, .. } => {
                    members.iter().find_map(|member| match member {
                        ast::ImplMember::Named { name, public, .. }
                            if name.span == source.member.declaration =>
                        {
                            Some(*public || claim.is_some())
                        }
                        _ => None,
                    })
                }
                _ => None,
            },
            Entry::Line(id) => match &module.expressions[id.0].kind {
                ExprKind::Bind {
                    pattern, public, ..
                } if module.patterns[pattern.0].span
                    == source.member.declaration =>
                {
                    Some(*public)
                }
                _ => None,
            },
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod name_preflight_tests {
    use super::*;

    #[test]
    fn arena_names_are_checked_before_queries() {
        for position in ["expression", "pattern", "type", "label"] {
            let source = if position == "label" {
                "pub f: (value: Integer) -> Integer"
            } else {
                "pub f: Integer -> Integer = x => x"
            };
            let mut declarations = Declarations::new();
            declarations.module("host", source).unwrap();
            check(&declarations, &[], Limits::default()).unwrap();
            for empty_component in [false, true] {
                let mut changed = declarations.clone();
                let module = &mut changed.modules[0].module;
                let name = match position {
                    "expression" => module
                        .expressions
                        .iter_mut()
                        .find_map(|e| match &mut e.kind {
                            ExprKind::Name(name) => Some(name),
                            _ => None,
                        })
                        .unwrap(),
                    "pattern" => module
                        .patterns
                        .iter_mut()
                        .find_map(|p| match &mut p.kind {
                            PatternKind::Name(name) => Some(name),
                            _ => None,
                        })
                        .unwrap(),
                    _ => module
                        .types
                        .iter_mut()
                        .find_map(|t| match &mut t.kind {
                            TypeKind::Named { name, .. }
                                if position == "type" =>
                            {
                                Some(name)
                            }
                            TypeKind::Labeled { name, .. }
                                if position == "label" =>
                            {
                                Some(name)
                            }
                            _ => None,
                        })
                        .unwrap(),
                };
                let site = name.span;
                name.segments.clear();
                if empty_component {
                    name.segments.push(String::new());
                }
                assert!(matches!(check(&changed, &[], Limits::default()),
                    Err(Error::InvalidContract {module: 1, site: actual}) if actual == site));
            }
        }
    }
}

#[cfg(test)]
mod intrinsic_catalog_tests {
    use super::*;

    #[test]
    fn private_context_includes_original_prelude_public_interface_excludes_it()
    {
        let declarations = Declarations::new();
        let public = check(&declarations, &[], Limits::default()).unwrap();
        assert!(public
            .members()
            .iter()
            .all(|source| source.member.origin != Origin::Prelude));
        let context = check_context_bounded(
            &declarations,
            SourceContext::raw(&[]),
            Limits::default(),
            Rc::new(crate::admission::RunMeter::new(
                crate::admission::RunLimits::default(),
            )),
        )
        .unwrap();
        let cloned = context.clone();
        assert!(Rc::ptr_eq(&context.members, &cloned.members));
        assert!(Rc::ptr_eq(&context.projections, &cloned.projections));
        assert!(Rc::ptr_eq(&context.checked, &cloned.checked));
        assert!(context
            .members()
            .iter()
            .any(|source| source.member.origin == Origin::Prelude
                && source.member.name == "map"));
        assert!(context
            .members()
            .iter()
            .any(|source| source.member.origin == Origin::Prelude
                && source.member.owner.is_some()));
    }
}

#[cfg(test)]
mod probe_memo_tests {
    use super::*;
    use crate::admission::{RunLimits, RunMeter};

    /// One interface check, with the probe memo on or bypassed: its outcome
    /// as Debug text, its run charges, and the stored probe count.
    fn run(
        declarations: &Declarations,
        files: &[(String, ast::Module)],
        capture: bool,
        limits: RunLimits,
        bypass: bool,
    ) -> (String, crate::admission::Charges, usize) {
        run_at(
            declarations,
            files,
            capture,
            limits,
            Limits::default(),
            bypass,
        )
    }

    fn run_at(
        declarations: &Declarations,
        files: &[(String, ast::Module)],
        capture: bool,
        limits: RunLimits,
        interface_limits: Limits,
        bypass: bool,
    ) -> (String, crate::admission::Charges, usize) {
        let meter = Rc::new(RunMeter::new(limits));
        let mut probes = Probes {
            bypass,
            ..Probes::default()
        };
        let outcome = check_with(
            declarations,
            SourceContext::raw(files),
            interface_limits,
            capture,
            Some(Rc::clone(&meter)),
            &mut probes,
        );
        let stored = probes.done.values().map(Vec::len).sum();
        (alloc::format!("{outcome:?}"), meter.charges(), stored)
    }

    /// The memo changes neither the interface, nor a refusal, nor a charge.
    fn same(
        declarations: &Declarations,
        files: &[(String, ast::Module)],
        capture: bool,
    ) {
        let (fresh, charges, all) =
            run(declarations, files, capture, RunLimits::default(), true);
        assert!(fresh.starts_with("Ok("), "{fresh}");
        let (memo, memo_charges, distinct) =
            run(declarations, files, capture, RunLimits::default(), false);
        assert_eq!(fresh, memo);
        assert_eq!(charges, memo_charges);
        assert!(distinct <= all);
        let exact = RunLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        let mut cuts = vec![exact];
        for amount in [0, 1] {
            cuts.extend([
                RunLimits {
                    nodes: charges.nodes.saturating_sub(amount),
                    ..exact
                },
                RunLimits {
                    edges: charges.edges.saturating_sub(amount),
                    ..exact
                },
                RunLimits {
                    members: charges.members.saturating_sub(amount),
                    ..exact
                },
                RunLimits {
                    work: charges.work.saturating_sub(amount as u64),
                    ..exact
                },
            ]);
        }
        for cut in cuts {
            let fresh = run(declarations, files, capture, cut, true);
            let memo = run(declarations, files, capture, cut, false);
            assert_eq!((fresh.0, fresh.1), (memo.0, memo.1));
        }
        let mut probes = Probes::default();
        check_with(
            declarations,
            SourceContext::raw(files),
            Limits::default(),
            capture,
            None,
            &mut probes,
        )
        .unwrap();
        let exact = probes.usage.unwrap();
        for limits in [
            exact,
            Limits {
                modules: exact.modules.saturating_sub(1),
                ..exact
            },
            Limits {
                members: exact.members.saturating_sub(1),
                ..exact
            },
            Limits {
                nodes: exact.nodes.saturating_sub(1),
                ..exact
            },
            Limits {
                work: exact.work.saturating_sub(1),
                ..exact
            },
        ] {
            let fresh = run_at(
                declarations,
                files,
                capture,
                RunLimits::default(),
                limits,
                true,
            );
            let memo = run_at(
                declarations,
                files,
                capture,
                RunLimits::default(),
                limits,
                false,
            );
            assert_eq!((fresh.0, fresh.1), (memo.0, memo.1));
        }
    }

    #[test]
    fn std_prelude_context_is_unchanged_and_reuses_probes() {
        let declarations = Declarations::new();
        same(&declarations, &[], true);
        let (_, _, all) =
            run(&declarations, &[], true, RunLimits::default(), true);
        let (_, _, distinct) =
            run(&declarations, &[], true, RunLimits::default(), false);
        // Natural's and U8's predicates are probed once per projector.
        assert!(distinct * 10 < all, "{distinct} of {all}");
    }

    #[test]
    fn host_predicates_defaults_and_files_are_unchanged() {
        let mut declarations = Declarations::new();
        declarations
            .module(
                "host",
                "pub type Positive: Integer where self > 0\n\
                 pub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\n\
                 helper: Vec<a> -> Integer = xs => 0\n\
                 pub read: R<a> -> Integer\n\
                 pub small: (x: U8) -> (y: Positive) -> Natural",
            )
            .unwrap();
        let file = crate::parse::parse(crate::lex::lex(
            "use host\npub twice: (n: U8) -> Natural = n => n\npub size = host.read",
        ))
        .unwrap();
        let files = [(String::from("main"), file)];
        same(&declarations, &files, true);
        same(&declarations, &files, false);
    }

    #[test]
    fn custom_prelude_predicates_and_defaults_keep_exact_charges() {
        let mut declarations = Declarations::new();
        let text = alloc::format!("{}\npub type Strict: Integer where self > 1\npub own: (x: Integer = 1) -> Strict\n", crate::decl::prelude_source());
        declarations.prelude =
            crate::decl::Namespace::parse("prelude", &text).unwrap();
        same(&declarations, &[], true);
    }

    #[test]
    fn invalid_metadata_keeps_refusal_and_charges() {
        let mut declarations = Declarations::new();
        declarations
            .module("m", "pub call: Integer -> Integer")
            .unwrap();
        declarations.modules[0].values[0].name.clear();
        for capture in [false, true] {
            let fresh =
                run(&declarations, &[], capture, RunLimits::default(), true);
            let memo =
                run(&declarations, &[], capture, RunLimits::default(), false);
            assert!(fresh.0.starts_with("Err("));
            assert_eq!((fresh.0, fresh.1), (memo.0, memo.1));
        }
    }

    /// `one`'s default is probed in its own context and in edited copies,
    /// and `Positive`'s predicate with self as its owner. Modules `m` and
    /// `n` share this text, so their expressions share indices.
    const PROBED: &str = "pub type Positive: Integer where self > 0\n\
         helper: Vec<a> -> Integer = xs => 0\n\
         pub one: (x: Vec<Integer>) -> (y: Integer = (helper x)) -> Integer\n\
         pub two: (x: Vec<b>) -> (w: c) -> Integer\n\
         pub small: (x: Positive) -> Natural";

    struct Fixture {
        declarations: Declarations,
        interface: Interface,
    }

    impl Fixture {
        fn new() -> Self {
            let mut declarations = Declarations::new();
            declarations.module("m", PROBED).unwrap();
            declarations.module("n", PROBED).unwrap();
            let interface = check_with(
                &declarations,
                SourceContext::raw(&[]),
                Limits::default(),
                false,
                None,
                &mut Probes::default(),
            )
            .unwrap();
            Self {
                declarations,
                interface,
            }
        }
        fn member(&self, module: &str, name: &str) -> SourceContract {
            let origin = Origin::Host(String::from(module));
            (**self
                .interface
                .members
                .iter()
                .find(|c| c.member.origin == origin && c.member.name == name)
                .unwrap())
            .clone()
        }
        fn positive(&self) -> crate::admission::Named {
            self.member("m", "small")
                .named
                .into_iter()
                .find(|named| !named.predicates.is_empty())
                .unwrap()
        }
    }

    /// One `Projector::probe` call: the contexts it sees and its inputs.
    struct Step {
        contexts: Vec<SourceContract>,
        named: Vec<crate::admission::Named>,
        source: SourceExpression,
        spots: Vec<(String, Span)>,
    }

    impl Step {
        /// The default of `contract`'s last place, in that contract.
        fn default(contract: SourceContract) -> Self {
            let source = contract.places.last().unwrap().default.clone();
            let source = source.unwrap();
            let (spots, _) = code_scope(&source.module, source.value);
            Self {
                contexts: vec![contract],
                named: Vec::new(),
                source,
                spots,
            }
        }
        /// The first predicate of `named`.
        fn predicate(named: crate::admission::Named) -> Self {
            let source = named.predicates[0].clone();
            let (spots, _) = code_scope(&source.module, source.value);
            Self {
                contexts: Vec::new(),
                named: vec![named],
                source,
                spots,
            }
        }
    }

    /// Runs `steps` on one projector, with the memo on or bypassed: each
    /// result, the final checked decisions, and the stored probe count.
    fn probe_all(
        fixture: &Fixture,
        steps: &[Step],
        bypass: bool,
    ) -> (Vec<String>, String, usize) {
        let mut meter = Meter::new(Limits::default());
        let mut probes = Probes {
            bypass,
            ..Probes::default()
        };
        let mut projector = Projector::new(
            &fixture.declarations,
            SourceContext::raw(&[]),
            &fixture.interface.members,
            &fixture.interface.checked,
            &mut meter,
            &mut probes,
        );
        let results = steps
            .iter()
            .map(|step| {
                projector.contexts.clone_from(&step.contexts);
                projector.named_contexts.clone_from(&step.named);
                let result = projector.probe(&step.source, &step.spots);
                alloc::format!("{result:?}")
            })
            .collect();
        let checked = alloc::format!("{:?}", projector.checked);
        (results, checked, probes.done.values().map(Vec::len).sum())
    }

    /// Probes one expression twice with inputs that differ in one key
    /// component. The results differ, so a memo that drops the component
    /// returns the first result again where a bypassed run does not.
    fn distinct(fixture: &Fixture, first: Step, second: Step) {
        let steps = [first, second];
        let fresh = probe_all(fixture, &steps, true);
        assert!(fresh.0[0].starts_with("Ok(Some("), "{}", fresh.0[0]);
        assert_ne!(fresh.0[0], fresh.0[1]);
        let memo = probe_all(fixture, &steps, false);
        assert_eq!(fresh.0, memo.0);
        assert_eq!(fresh.1, memo.1);
    }

    #[test]
    fn probe_memo_keys_the_result_type() {
        let fixture = Fixture::new();
        let one = fixture.member("m", "one");
        let mut natural = one.clone();
        natural.places[1].ty = super::super::prelude("Natural");
        distinct(&fixture, Step::default(one), Step::default(natural));
    }

    #[test]
    fn probe_memo_keys_the_earlier_slots() {
        let fixture = Fixture::new();
        let one = fixture.member("m", "one");
        let mut naturals = one.clone();
        naturals.places[0].ty = Type::named(
            Origin::Prelude,
            "Vec",
            vec![super::super::prelude("Natural")],
        );
        distinct(&fixture, Step::default(one), Step::default(naturals));
    }

    #[test]
    fn probe_memo_keys_the_reserved_variables() {
        let fixture = Fixture::new();
        let one = fixture.member("m", "one");
        // Same slots, but `two`'s two binders are reserved first.
        let mut binders = one.clone();
        binders.member.declaration =
            fixture.member("m", "two").member.declaration;
        distinct(&fixture, Step::default(one), Step::default(binders));
    }

    #[test]
    fn probe_memo_keys_the_origin() {
        let fixture = Fixture::new();
        distinct(
            &fixture,
            Step::default(fixture.member("m", "one")),
            Step::default(fixture.member("n", "one")),
        );
    }

    #[test]
    fn probe_memo_keys_the_spots() {
        let fixture = Fixture::new();
        let first = Step::predicate(fixture.positive());
        // A predicate's self slot sits at its first spot.
        let mut second = Step::predicate(fixture.positive());
        second.spots[0].1 = Span { start: 1, end: 2 };
        distinct(&fixture, first, second);
    }

    #[test]
    fn probe_memo_keys_the_owner() {
        let fixture = Fixture::new();
        let first = Step::predicate(fixture.positive());
        // `self > 0` does not check when self is a `Bool`.
        let mut boolean = fixture.positive();
        boolean.shape.ty = super::super::prelude("Bool");
        distinct(&fixture, first, Step::predicate(boolean));
    }

    #[test]
    fn probe_memo_keys_the_predicate_flag() {
        let fixture = Fixture::new();
        let positive = fixture.positive();
        // The same expression as a plain `Bool` default with the same owner
        // has no self slot.
        let mut plain = fixture.member("m", "small");
        plain.member.owner = Some(positive.shape.ty.clone());
        plain.places = vec![crate::admission::Place {
            place: typed::Place::Result,
            ty: super::super::prelude("Bool"),
            default: Some(positive.predicates[0].clone()),
        }];
        distinct(&fixture, Step::predicate(positive), Step::default(plain));
    }

    #[test]
    fn probe_memo_hit_replays_the_checked_decisions() {
        let fixture = Fixture::new();
        let one = fixture.member("m", "one");
        let steps = [Step::default(one.clone()), Step::default(one)];
        let fresh = probe_all(&fixture, &steps, true);
        let memo = probe_all(&fixture, &steps, false);
        assert_eq!(memo.2, 1);
        assert_eq!(fresh.0, memo.0);
        assert_eq!(fresh.1, memo.1);
    }
}

#[cfg(test)]
mod resolution_memo_tests {
    use super::*;

    #[test]
    fn projector_rechecks_a_bound_file_and_its_expression() {
        use crate::library::{self, Binding, Source};
        let declarations = Declarations::new();
        let input = library::prepare_bound(
            &[
                Source {
                    name: "owner",
                    text: "use leaf.n\npub answer = n",
                    dependencies: &["target"],
                },
                Source {
                    name: "target",
                    text: "pub n = 7",
                    dependencies: &[],
                },
            ],
            &["owner"],
            &declarations,
            library::Limits {
                modules: 2,
                source_bytes: 1000,
            },
            &[Binding {
                owner: "owner",
                local: "leaf",
                target: "target",
            }],
        )
        .unwrap();
        let mut meter = Meter::new(Limits::default());
        let mut probes = Probes::default();
        let mut projector = Projector::new(
            &declarations,
            input.context(),
            &[],
            &[],
            &mut meter,
            &mut probes,
        );
        let origin = Origin::File(String::from("owner"));
        let (site, value) =
            binding_named(projector.module(&origin).unwrap(), "answer")
                .unwrap();
        let contract = projector.foreign_contract(&origin, site).unwrap();
        assert_eq!(contract.member.origin, origin);
        let body = contract.body.as_ref().unwrap();
        assert_eq!(body.value, value);
        let resolved = projector.resolved_expression(body, &[], None).unwrap();
        assert_eq!(
            resolved.imports[0].root,
            Origin::File(String::from("target"))
        );
        assert_eq!(
            resolved.imports[0].targets,
            [Target::Value {
                origin: Origin::File(String::from("target")),
                name: String::from("n")
            }]
        );
    }

    type ResolutionInput = (Origin, usize, Vec<(String, Span)>, Option<String>);

    fn resolutions(
        declarations: &Declarations,
        inputs: &[ResolutionInput],
        bypass: bool,
    ) -> Vec<Rc<Resolved>> {
        let mut meter = Meter::new(Limits::default());
        let mut probes = Probes {
            bypass,
            ..Probes::default()
        };
        let mut projector = Projector::new(
            declarations,
            SourceContext::raw(&[]),
            &[],
            &[],
            &mut meter,
            &mut probes,
        );
        inputs
            .iter()
            .map(|(origin, expression, spots, owner)| {
                let module = Rc::new(projector.module(origin).unwrap().clone());
                projector
                    .resolved_expression(
                        &SourceExpression {
                            origin: origin.clone(),
                            module,
                            value: ExprId(*expression),
                        },
                        spots,
                        owner.as_deref(),
                    )
                    .unwrap()
            })
            .collect()
    }

    #[test]
    fn expression_resolution_keys_every_input() {
        let mut declarations = Declarations::new();
        let text = "pub type A { pub x: Integer }\npub type B { pub y: Integer }\npub helper: Integer\npub value: (x: Integer) -> (y: Integer = (x, Self.x, helper)) -> Integer\npub other: (y: Integer = B.y) -> Integer\n";
        declarations.module("m", text).unwrap();
        declarations.module("n", text).unwrap();
        let module = &declarations.modules[0].module;
        let expression = module
            .expressions
            .iter()
            .position(|e| matches!(&e.kind, ExprKind::Tuple(_)))
            .unwrap();
        let other = module.expressions.iter().position(|e| matches!(&e.kind,
            ExprKind::Name(name) if name.segments.first().is_some_and(|s| s == "B"))).unwrap();
        let origin = Origin::Host(String::from("m"));
        let first = (
            origin.clone(),
            expression,
            vec![(String::from("x"), Span { start: 1, end: 2 })],
            None,
        );
        let inputs = [
            first.clone(),
            (
                Origin::Host(String::from("n")),
                expression,
                first.2.clone(),
                None,
            ),
            (origin.clone(), other, first.2.clone(), None),
            (
                origin.clone(),
                expression,
                vec![(String::from("x"), Span { start: 3, end: 4 })],
                None,
            ),
            (origin, expression, first.2.clone(), Some(String::from("A"))),
            first,
        ];
        let fresh = resolutions(&declarations, &inputs, true);
        let memo = resolutions(&declarations, &inputs, false);
        assert_eq!(fresh, memo);
        for resolved in &fresh[1..5] {
            assert_ne!(fresh[0], *resolved);
        }
        assert!(Rc::ptr_eq(&memo[0], &memo[5]));
    }

    #[test]
    fn resolution_dies_with_its_input_set() {
        let mut first = Declarations::new();
        first
            .module("m", "pub value: (x: Integer = missing) -> Integer")
            .unwrap();
        let mut second = first.clone();
        second.commands("pub missing: Integer").unwrap();
        let module = &first.modules[0].module;
        let expression = module
            .expressions
            .iter()
            .position(|e| {
                matches!(&e.kind,
            ExprKind::Name(name) if super::super::last(name) == "missing")
            })
            .unwrap();
        let inputs = [(
            Origin::Host(String::from("m")),
            expression,
            Vec::new(),
            None,
        )];
        let a = resolutions(&first, &inputs, false);
        let b = resolutions(&second, &inputs, false);
        assert_ne!(a, b);
        assert_eq!(b, resolutions(&second, &inputs, true));
    }
}

#[cfg(test)]
mod startup_charge_tests {
    use super::*;
    use crate::{
        admission::{Charges, CheckedSession, Executable, ProducerLimits},
        check,
        embed::Outcome,
    };

    fn preparation(
        declarations: &Declarations,
        script: bool,
        limits: ProducerLimits,
    ) -> Result<Charges, String> {
        let report = if script {
            Executable::check_script(
                "1",
                "main",
                Vec::new(),
                declarations,
                check::Options::default(),
                Limits::default(),
                limits,
            )
        } else {
            CheckedSession::new(
                declarations.clone(),
                check::Options::default(),
                Limits::default(),
                limits,
            )
            .map(|mut session| match session.line("1") {
                Outcome::Done(report) => report,
                Outcome::Request(_) => panic!("no files requested"),
            })
            .and_then(core::convert::identity)
        };
        report
            .map(|r| r.executable().unwrap().preparation_charges())
            .map_err(|e| alloc::format!("{e:?}"))
    }

    #[test]
    fn first_line_and_script_keep_exact_charges() {
        let declarations = Declarations::new();
        for script in [false, true] {
            let run = |limits, bypass| {
                BYPASS_RESOLUTION.with(|flag| flag.set(bypass));
                let outcome = preparation(&declarations, script, limits);
                BYPASS_RESOLUTION.with(|flag| flag.set(false));
                outcome
            };
            let charges = run(ProducerLimits::default(), false).unwrap();
            assert_eq!(Ok(charges), run(ProducerLimits::default(), true));
            let exact = ProducerLimits {
                nodes: charges.nodes,
                edges: charges.edges,
                members: charges.members,
                work: charges.work,
            };
            for limits in [
                exact,
                ProducerLimits {
                    nodes: charges.nodes - 1,
                    ..exact
                },
                ProducerLimits {
                    edges: charges.edges - 1,
                    ..exact
                },
                ProducerLimits {
                    members: charges.members - 1,
                    ..exact
                },
                ProducerLimits {
                    work: charges.work - 1,
                    ..exact
                },
            ] {
                assert_eq!(run(limits, false), run(limits, true));
            }
        }
    }
}
