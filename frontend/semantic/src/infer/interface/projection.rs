//! A member's projection: its identity, the atoms a check writes, their stored
//! form, and the bounded copies a cache entry or a transfer makes.
use crate::hir::{ConversionMode, Derived, Mode, Rebuild};
use crate::{
    ast,
    decl::origin::origin,
    meter::transfer::{TransferBound, TransferError, TransferMeter},
    resolve::Origin,
    typed::{self, contract::SourceContract, transfer::source_type},
    types::{Obligation, Type, TypeName},
};
use alloc::{boxed::Box, string::String, vec, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) origin: Origin,
    pub(super) owner: Option<TypeName>,
    pub(super) name: String,
    pub(super) claim: Option<Type>,
    pub(super) shape: Type,
    pub(super) owner_shape: Option<Type>,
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
pub(super) fn nominal(ty: &Type) -> Option<TypeName> {
    match ty {
        Type::Named { name, .. } => Some(name.clone()),
        Type::Limited { name, .. } => nominal(name),
        _ => None,
    }
}
impl Identity {
    pub(super) fn new(source: &SourceContract) -> Self {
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
/// A flat structural projection, with its own traversal order rather than AST IDs.
#[derive(Clone, Debug)]
pub struct Projection {
    pub(super) identity: Identity,
    pub(super) available: bool,
    pub(super) atoms: Atoms,
    pub(super) modules: Vec<Origin>,
    pub(super) members: usize,
}
/// A projection's atoms. A check builds them; a compilation cache hit keeps
/// their stored bytes and decodes them on first use, as a run compares only
/// the projections its host calls select.
#[derive(Clone)]
pub(super) struct Atoms {
    pub(super) ready: core::cell::OnceCell<Vec<Atom>>,
    /// The entry's bytes for these atoms; empty when they were built.
    pub(super) stored: Vec<u8>,
}
impl Atoms {
    pub(super) fn built(atoms: Vec<Atom>) -> Self {
        Self {
            ready: core::cell::OnceCell::from(atoms),
            stored: Vec::new(),
        }
    }
    /// The atoms, decoded from the stored bytes on first use. The entry
    /// passed its checksum before anything here was read, so only a forged
    /// entry, which the trusted store excludes, can fail to decode; it reads
    /// as no atoms rather than a panic.
    pub(super) fn get(&self) -> &[Atom] {
        self.ready.get_or_init(|| {
            use crate::codec::{Codec, Reader};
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
        let mut inner = crate::codec::Writer::new();
        inner.uint(atoms.len() as u64);
        for atom in atoms {
            crate::codec::Codec::put(atom, &mut inner);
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
impl crate::codec::Codec for Atoms {
    fn put(&self, out: &mut crate::codec::Writer) {
        if !self.stored.is_empty() {
            out.blob(&self.stored);
            return;
        }
        match self.encoded() {
            Some(bytes) => out.blob(&bytes),
            None => out.fail(),
        }
    }
    fn get(input: &mut crate::codec::Reader<'_>) -> crate::codec::Result<Self> {
        Ok(Self {
            ready: core::cell::OnceCell::new(),
            stored: input.blob()?.to_vec(),
        })
    }
}
crate::codec::codec_struct!(Projection {
    identity,
    available,
    atoms,
    modules,
    members
});
crate::codec::codec_struct!(Identity {
    origin,
    owner,
    name,
    claim,
    shape,
    owner_shape,
    binders
});
crate::codec::codec_enum!(Atom {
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
    pub fn cache_copy(
        &self,
        meter: &mut TransferMeter,
    ) -> Result<Self, TransferError> {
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
                .map(|module| origin(meter, module))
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
    pub fn transfer_copy(
        &self,
        meter: &mut TransferMeter,
    ) -> Result<Self, TransferError> {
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
                    Atom::Literal(typed::transfer::literal(meter, literal)?)
                }
                Atom::Type(ty) => Atom::Type(
                    source_type(meter, ty)?.0.pop().expect("one type"),
                ),
                Atom::Bounds(types) => {
                    meter.payload::<Type>(types.len())?;
                    let mut copied = crate::types::SourceTypes::default();
                    meter.grow(&mut copied.0, types.len())?;
                    for ty in types {
                        copied.0.push(
                            source_type(meter, ty)?.0.pop().expect("one bound"),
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
                        let mut left = source_type(meter, left)?;
                        let mut right = source_type(meter, right)?;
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
                Atom::Origin(origin) => {
                    Atom::Origin(self::origin(meter, origin)?)
                }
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
                                whole: whole
                                    .as_ref()
                                    .map(|(negative, magnitude)| {
                                        meter.add(TransferBound::Bytes, 1)?;
                                        Ok::<_, TransferError>((
                                            *negative,
                                            meter.magnitude(magnitude)?,
                                        ))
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
            copied.modules.push(origin(meter, module)?);
        }
        Ok(copied)
    }
}

impl Identity {
    fn transfer_copy(
        &self,
        meter: &mut TransferMeter,
    ) -> Result<Self, TransferError> {
        meter.node()?;
        meter.add(TransferBound::Bytes, 11)?;
        let mut copied = Self {
            origin: origin(meter, &self.origin)?,
            owner: None,
            name: meter.text(&self.name)?,
            claim: None,
            shape: Type::Unit,
            owner_shape: None,
            binders: self.binders,
        };
        if let Some(owner) = &self.owner {
            copied.owner = Some(TypeName {
                origin: origin(meter, &owner.origin)?,
                name: meter.text(&owner.name)?,
            });
        }
        if let Some(claim) = &self.claim {
            copied.claim = source_type(meter, claim)?.0.pop();
        }
        copied.shape = source_type(meter, &self.shape)?.0.pop().expect("shape");
        if let Some(owner) = &self.owner_shape {
            copied.owner_shape = source_type(meter, owner)?.0.pop();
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
pub(super) enum Atom {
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
    Derived(Derived),
    Cast(typed::CastRow),
    Forms(crate::types::Lit),
    Bounds(Vec<Type>),
    Mode(Mode),
    Rebuild(Rebuild),
    Conversion(ConversionMode),
}
