use super::{Origin, Target};
use crate::ast::Module;
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};

/// A name's span in the session's text: the key of a frozen binding.
pub type Site = (usize, usize);

/// A type an accepted line declared: its line and its name.
pub type Owner = (usize, String);

/// The definitions and modules available to subsequent lines during resolution.
#[derive(Clone, Debug, Default)]
pub struct Accepted {
    modules: Vec<Rc<Module>>,
    pub values: BTreeMap<String, Target>,
    pub types: BTreeMap<String, Target>,
    /// The lines holding impls of a type, in order.
    pub impls: BTreeMap<Owner, Vec<usize>>,
    /// An inherent member of a type, by name: its binding's site.
    pub members: BTreeMap<(Owner, String), Site>,
    /// A type's written constructor: its binding's site.
    pub constructors: BTreeMap<Owner, Site>,
}

impl Accepted {
    pub(crate) const EMPTY: Self = Self {
        modules: Vec::new(),
        values: BTreeMap::new(),
        types: BTreeMap::new(),
        impls: BTreeMap::new(),
        members: BTreeMap::new(),
        constructors: BTreeMap::new(),
    };

    #[doc(hidden)]
    pub fn modules(&self) -> &[Rc<Module>] {
        &self.modules
    }

    pub(crate) fn push_module(&mut self, module: Module) {
        self.modules.push(Rc::new(module));
    }

    pub(crate) fn pop_module(&mut self) {
        self.modules.pop();
    }

    /// The module of an accepted line's declaration.
    pub fn module(&self, origin: &Origin) -> Option<&Module> {
        match origin {
            Origin::Line(index) => self.modules.get(*index).map(|m| &**m),
            _ => None,
        }
    }
}
