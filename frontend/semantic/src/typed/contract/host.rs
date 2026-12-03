use crate::{
    hir::{host::HostSlot, Implementation, Type},
    token::Span,
};
use alloc::vec::Vec;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostTables {
    pub targets: Vec<IndexedTarget>,
    pub uses: Vec<IndexedUse>,
    pub rows: Vec<IndexedRow>,
    pub checked: Vec<crate::typed::DeclaredExpression>,
}

impl HostTables {
    #[must_use]
    pub fn read(slot: &HostSlot) -> &Self {
        const EMPTY: &HostTables = &HostTables {
            targets: Vec::new(),
            uses: Vec::new(),
            rows: Vec::new(),
            checked: Vec::new(),
        };
        slot.data().map_or(EMPTY, |data| {
            data.downcast_ref().expect("host side carries HostTables")
        })
    }

    pub fn get_mut(slot: &mut HostSlot) -> Option<&mut Self> {
        slot.data_mut().map(|data| {
            data.downcast_mut().expect("host side carries HostTables")
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedUse {
    pub node: usize,
    pub origin: crate::resolve::Origin,
    pub site: crate::typed::contract::UseSite,
    pub usage: crate::typed::contract::ContractUse,
    pub callable: Type,
    pub meanings: Vec<Type>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedTarget {
    pub origin: crate::resolve::Origin,
    pub site: Span,
    pub target: Implementation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedRow {
    pub dispatch: usize,
    pub row: usize,
    pub usage: crate::typed::contract::ContractUse,
    pub callable: Type,
    pub meanings: Vec<Type>,
}
