//! The projector: the state of one projection walk, the atoms it writes, the
//! module arenas it reads.
use super::{
    cost::{charge_module, origin_cost, type_cost},
    invalid,
    probe::Probes,
    projection::{Atom, Identity},
    work::Work,
};
use crate::hir::Derived;
use crate::{
    ast,
    decl::Declarations,
    meter::declarations::{DeclarationMeter, Error},
    resolve::{sources::SourceContext, Origin},
    token::Span,
    typed::{self, contract::SourceContract},
    types::{Obligation, Type, TypeName, Var},
};
use alloc::{
    boxed::Box,
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    string::String,
    vec::Vec,
};

pub(super) struct Projector<'a> {
    pub(super) declarations: &'a Declarations,
    pub(super) context: SourceContext<'a>,
    pub(super) sources: &'a [Rc<SourceContract>],
    pub(super) checked: Vec<typed::DeclaredExpression>,
    pub(super) code_active: BTreeSet<(Origin, usize)>,
    pub(super) contexts: Vec<SourceContract>,
    pub(super) named_contexts: Vec<crate::typed::contract::Named>,
    pub(super) named_seen: BTreeSet<TypeName>,
    pub(super) arenas: BTreeMap<Origin, Rc<ast::Module>>,
    pub(super) source_cache: BTreeMap<(Origin, Span), Rc<SourceContract>>,
    pub(super) pending: VecDeque<Work>,
    pub(super) instances: Vec<(Origin, Span, Vec<Type>)>,
    pub(super) walked: Vec<(Type, Derived)>,
    pub(super) bindings: Vec<(Type, Type)>,
    pub(super) builtins: Vec<(Span, Type)>,
    pub(super) meter: &'a mut DeclarationMeter,
    pub(super) atoms: Vec<Atom>,
    pub(super) dependencies: Vec<(Origin, Span)>,
    pub(super) modules: BTreeSet<Origin>,
    pub(super) locals: BTreeMap<Span, usize>,
    pub(super) variables: Vec<(Var, Var)>,
    pub(super) rigids: Vec<(String, Var)>,
    pub(super) probes: &'a mut Probes,
}

impl<'a> Projector<'a> {
    pub(super) fn new(
        declarations: &'a Declarations,
        context: SourceContext<'a>,
        sources: &'a [Rc<SourceContract>],
        checked: &'a [typed::DeclaredExpression],
        meter: &'a mut DeclarationMeter,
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
    pub(super) fn atom(&mut self, atom: Atom) -> Result<(), Error> {
        self.meter.nodes(1)?;
        self.atoms.push(atom);
        Ok(())
    }
    pub(super) fn global(
        &mut self,
        source: &SourceContract,
    ) -> Result<(), Error> {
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
    pub(super) fn tag(&mut self, tag: u8) -> Result<(), Error> {
        self.atom(Atom::Tag(tag))
    }
    pub(super) fn text(&mut self, text: &str) -> Result<(), Error> {
        self.meter.work(text.len() as u64)?;
        self.atom(Atom::Text(text.into()))
    }
    pub(super) fn count(&mut self, count: usize) -> Result<(), Error> {
        self.atom(Atom::Count(count))
    }
    pub(super) fn boolean(&mut self, value: bool) -> Result<(), Error> {
        self.atom(Atom::Bool(value))
    }
    pub(super) fn optional_type(
        &mut self,
        ty: Option<&Type>,
    ) -> Result<(), Error> {
        self.boolean(ty.is_some())?;
        if let Some(ty) = ty {
            self.source_type(ty)?;
        }
        Ok(())
    }
    pub(super) fn source_type(&mut self, ty: &Type) -> Result<(), Error> {
        self.meter.work(type_cost(ty))?;
        self.atom(Atom::Type(ty.clone()))
    }
    pub(super) fn obligations(
        &mut self,
        obligations: &[Obligation],
    ) -> Result<(), Error> {
        self.meter.work(obligations.len() as u64)?;
        self.atom(Atom::Obligations(obligations.to_vec()))
    }
    pub(super) fn arena(
        &mut self,
        origin: &Origin,
    ) -> Result<Rc<ast::Module>, Error> {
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
    pub(super) fn module(&self, origin: &Origin) -> Option<&'a ast::Module> {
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
}
