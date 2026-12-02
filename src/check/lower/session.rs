use super::{hir, Index, Origin, Rc, RefCell, Shape, TypeName, Vec};
use crate::typed::contract::host::{
    HostTables, IndexedRow, IndexedTarget, IndexedUse,
};
use alloc::collections::BTreeMap;
use core::cell::{Ref, RefMut};

impl Index {
    pub fn install_host(&self, host: hir::host::HostSlot) {
        self.store.tables.borrow_mut().host = host;
    }

    /// Queries own a copy of the tables and cannot update accepted units.
    pub fn fork(&self) -> Self {
        Self {
            store: self.store.fork(),
            ..self.clone()
        }
    }

    pub fn session(&mut self, line: usize, typed: &crate::typed::Typed) {
        self.store.written_members = Some(Vec::new());
        let home = Origin::Line(line);
        self.home = Some(home.clone());
        while self.weak_slots.len() < typed.weak.bindings().len() {
            let slot = self.store.push_session_meaning(None);
            self.weak_slots.push(slot);
        }
        self.weak_before
            .insert(home.clone(), typed.weak_before as usize);
        for (variable, weak) in &typed.session_variables {
            self.session_variables
                .insert((home.clone(), *variable), self.weak_slots[*weak]);
        }
        // Frozen weak-variable indices differ from inference's raw
        // indices: in the frozen numbering every slot is its number.
        let origin = Origin::This;
        self.weak_before
            .insert(origin.clone(), self.weak_slots.len());
        for (index, binding) in typed.weak.bindings().iter().enumerate() {
            let value = binding.as_ref().map(|ty| {
                let ty = ty.rehome(&home);
                self.ty(&origin, &typed.weak.apply(&ty))
            });
            *self.store.session_meaning_mut(self.weak_slots[index]) = value;
        }
        self.weak_before.remove(&origin);
    }

    pub(crate) fn take_written_members(&mut self) -> Vec<usize> {
        self.store.written_members.take().unwrap_or_default()
    }
}

/// The lengths of the append-only tables and of the index's own
/// sequences before a session line is emitted.
#[derive(Clone, Debug)]
pub struct Mark {
    instantiations: usize,
    host_targets: usize,
    host_uses: usize,
    host_rows: usize,
    host_checked: usize,
    captured_sources: usize,
    namespaces: usize,
    prelude_namespace: Option<usize>,
    keys: usize,
    meanings: usize,
    dispatch: usize,
    definitions: usize,
    declarations: usize,
    modules: usize,
    tests: usize,
    entries: usize,
    nodes: usize,
    slots: usize,
    session_meanings: usize,
    parameters: usize,
    constant_defaults: usize,
    weak_slots: usize,
    emitted: usize,
    home: Option<Origin>,
}

/// A session line's mark and the writes it made to what existed before
/// it: what undoes the line.
#[derive(Clone, Debug)]
pub struct Journal {
    mark: Mark,
    undos: Vec<Undo>,
}

impl Journal {
    /// How many value definitions and modules stood before the line.
    pub const fn before(&self) -> (usize, usize) {
        (self.mark.definitions, self.mark.modules)
    }

    /// How many limit tests stood before the line.
    pub const fn tests_before(&self) -> usize {
        self.mark.tests
    }
}

/// A write a session line made to something that existed before it,
/// with what was there.
#[derive(Clone, Debug)]
enum Undo {
    Meaning(usize, hir::Meaning),
    SessionMeaning(usize, Option<hir::Type>),
    SlotEntry(usize, hir::Slot),
    Node(usize, hir::Node),
    Rows(usize, usize),
    Slot((Origin, crate::token::Span), Option<usize>),
    Shape(TypeName, Option<(Origin, Shape)>),
    Visible(crate::token::Span, Option<usize>),
    SourceModule(Origin, Option<Rc<crate::ast::Module>>),
}

impl Index {
    /// Start a session line that may still be refused: later writes to
    /// what exists are journaled, so `rollback` restores the index
    /// without copying it.
    pub fn begin(&mut self) {
        let tables = self.store.tables();
        let host = HostTables::read(&tables.host);
        let mark = Mark {
            instantiations: tables.instantiations.len(),
            host_targets: host.targets.len(),
            host_uses: host.uses.len(),
            host_rows: host.rows.len(),
            host_checked: host.checked.len(),
            captured_sources: self.store.captured_sources.len(),
            namespaces: tables.namespaces.len(),
            prelude_namespace: tables.prelude_namespace,
            keys: tables.keys.len(),
            meanings: tables.meanings.len(),
            dispatch: tables.dispatch.len(),
            definitions: tables.definitions.len(),
            declarations: tables.declarations.len(),
            modules: tables.modules.len(),
            tests: tables.tests.len(),
            entries: tables.entries.len(),
            nodes: tables.nodes.len(),
            slots: tables.slots.len(),
            session_meanings: tables.session_meanings.len(),
            parameters: self.parameters.len(),
            constant_defaults: self.constant_defaults.len(),
            weak_slots: self.weak_slots.len(),
            emitted: self.emitted.len(),
            home: self.home.clone(),
        };
        drop(tables);
        self.store.journal = Some(Journal {
            mark,
            undos: Vec::new(),
        });
    }

    /// Keep the line. Its journal is returned: given back to `withdraw`
    /// before another line is kept, it undoes the line.
    ///
    /// # Panics
    /// If no line was begun.
    pub const fn commit(&mut self) -> Journal {
        self.store.journal.take().expect("a line was begun")
    }

    /// Undo a kept line, given its journal, while no line kept after it
    /// stands.
    pub fn withdraw(&mut self, journal: Journal) {
        self.undo(journal);
    }

    /// Undo the line begun last.
    pub fn rollback(&mut self) {
        if let Some(journal) = self.store.journal.take() {
            self.undo(journal);
        }
    }

    /// The store back to its mark, then the index's own collections.
    fn undo(&mut self, journal: Journal) {
        let line = self.home.clone();
        let mark = self.store.undo(journal);
        self.namespaces.retain(|_, index| *index < mark.namespaces);
        self.meanings.retain(|_, index| *index < mark.meanings);
        self.parameters.retain(|_, index| *index < mark.parameters);
        self.definitions
            .retain(|_, index| *index < mark.definitions);
        self.declarations
            .retain(|_, index| *index < mark.declarations);
        self.dispatch.retain(|_, index| *index < mark.dispatch);
        for tests in self.gates.values_mut() {
            tests.retain(|test| *test < mark.tests);
        }
        self.gates.retain(|_, tests| !tests.is_empty());
        self.constant_defaults.truncate(mark.constant_defaults);
        self.weak_slots.truncate(mark.weak_slots);
        self.emitted.truncate(mark.emitted);
        if line != mark.home {
            if let Some(line) = &line {
                self.session_variables.retain(|(home, _), _| home != line);
                self.weak_before.remove(line);
            }
        }
        self.home = mark.home;
    }
}

/// The tables a session's units share, with the index's maps that a
/// later line may overwrite. Its fields are private to this module: an
/// append is free, and a write to an entry that stood before the line
/// goes through a method here that journals it, so no writer can leave
/// a write out of `rollback` and `withdraw`.
#[derive(Clone, Debug, Default)]
pub struct Store {
    tables: Rc<RefCell<hir::Tables>>,
    /// Collected only while emitting a session line; scripts need no delivery.
    written_members: Option<Vec<usize>>,
    slots: BTreeMap<(Origin, crate::token::Span), usize>,
    shapes: BTreeMap<TypeName, (Origin, Shape)>,
    visible: BTreeMap<crate::token::Span, usize>,
    source_modules: BTreeMap<Origin, Rc<crate::ast::Module>>,
    captured_sources: Vec<Rc<crate::typed::Typed>>,
    /// While a session line may still be refused: its mark and the
    /// writes it made to what existed before it.
    journal: Option<Journal>,
}

// The final owner of captured checked results: drain them iteratively.
impl Drop for Store {
    fn drop(&mut self) {
        crate::typed::drain_typed(core::mem::take(&mut self.captured_sources));
    }
}

/// An append to one of the tables, returning the new entry's index.
macro_rules! append {
    ($($name:ident: $field:ident, $ty:ty $(=> $access:ident)?;)*) => {
        $(
            pub fn $name(&self, value: $ty) -> usize {
                let mut tables = self.tables.borrow_mut();
                $(let tables = $access(&mut tables.host);)?
                tables.$field.push(value);
                tables.$field.len() - 1
            }
        )*
    };
}

fn host_for_write(slot: &mut hir::host::HostSlot) -> &mut HostTables {
    HostTables::get_mut(slot)
        .expect("the driver installs the host side before lowering")
}

impl Store {
    pub fn capture_checked(&mut self, typed: &Rc<crate::typed::Typed>) {
        if typed.declared.is_empty()
            && typed.default_instances.is_empty()
            && typed.tests.iter().all(|test| test.expression.is_none())
        {
            return;
        }
        if self
            .captured_sources
            .iter()
            .any(|old| Rc::ptr_eq(old, typed))
        {
            return;
        }
        self.captured_sources.push(Rc::clone(typed));
        for expression in typed
            .declared
            .iter()
            .chain(typed.default_instances.values())
            .chain(
                typed
                    .tests
                    .iter()
                    .filter_map(|test| test.expression.as_ref()),
            )
        {
            self.push_host_checked(expression.clone());
        }
    }

    pub fn capture_host_target(&self, target: IndexedTarget) {
        if target.origin == Origin::Prelude
            || HostTables::read(&self.tables().host)
                .targets
                .contains(&target)
        {
            return;
        }
        self.push_host_target(target);
    }

    /// A fixed declaration-environment fact, not line-local runtime identity.
    pub fn resources(&self, present: bool) {
        self.tables.borrow_mut().has_resources = present;
    }

    /// The tables, for reading.
    pub fn tables(&self) -> Ref<'_, hir::Tables> {
        self.tables.borrow()
    }

    /// The first node of the line being emitted, or 0 outside a session
    /// line: every node from it on is the line's own.
    pub fn first_node(&self) -> usize {
        self.journal
            .as_ref()
            .map_or(0, |journal| journal.mark.nodes)
    }

    /// The tables an emitted unit shares with later stages.
    pub fn unit(&self) -> Rc<RefCell<hir::Tables>> {
        Rc::clone(&self.tables)
    }

    /// An own copy of the tables and maps, for a query; no journal.
    fn fork(&self) -> Self {
        let mut fork = self.clone();
        fork.tables = Rc::new(RefCell::new(self.tables.borrow().clone()));
        fork.journal = None;
        fork
    }

    pub(super) fn associate_instantiation(
        &self,
        node: usize,
        dispatch: usize,
        row: usize,
        meter: Option<&crate::meter::RunMeter>,
    ) {
        let mut tables = self.tables.borrow_mut();
        if let Some(meter) = meter {
            let result = (|| {
                meter.work(
                    u64::try_from(tables.instantiations.len())
                        .map_err(|_| crate::meter::RunBound::Work)?
                        .checked_add(1)
                        .ok_or(crate::meter::RunBound::Work)?,
                )?;
                meter.edges(2)
            })();
            if let Err(bound) = result {
                meter.refuse(bound);
                return;
            }
        }
        if let Some(record) = tables
            .instantiations
            .iter_mut()
            .find(|record| record.node == node)
        {
            debug_assert!(self
                .journal
                .as_ref()
                .is_none_or(|journal| node >= journal.mark.nodes));
            debug_assert!(record.row.is_none());
            record.row = Some((dispatch, row));
        }
    }

    pub fn push_namespace(
        &self,
        label: alloc::string::String,
        prelude: bool,
    ) -> usize {
        let mut tables = self.tables.borrow_mut();
        let index = tables.namespaces.len();
        tables.namespaces.push(label);
        if prelude {
            tables.prelude_namespace = Some(index);
        }
        index
    }

    append! {
        push_instantiation: instantiations, hir::Instantiation;
        push_host_target: targets, IndexedTarget => host_for_write;
        push_host_use: uses, IndexedUse => host_for_write;
        push_host_row: rows, IndexedRow => host_for_write;
        push_host_checked: checked, crate::typed::DeclaredExpression => host_for_write;
        push_key: keys, alloc::string::String;
        push_meaning: meanings, hir::Meaning;
        push_dispatch: dispatch, hir::Dispatch;
        push_definition: definitions, hir::Definition;
        push_declaration: declarations, hir::Declaration;
        push_module: modules, hir::Module;
        push_test: tests, hir::Test;
        push_entry: entries, hir::Entry;
        push_node: nodes, hir::Node;
        push_slot: slots, hir::Slot;
        push_session_meaning: session_meanings, Option<hir::Type>;
    }

    /// Journal a write, when a line may be refused and what it changes
    /// stood before the line.
    fn note(&mut self, undo: impl FnOnce(&hir::Tables, &Mark) -> Option<Undo>) {
        if let Some(Journal { mark, undos }) = &mut self.journal {
            if let Some(undo) = undo(&self.tables.borrow(), mark) {
                undos.push(undo);
            }
        }
    }

    /// Point this line's host uses recorded on node `from` at `to`, where
    /// the call moved; an earlier line's uses never name a moved node.
    /// With `keep_cast`, a cast's own use stays on `from`, the adapter
    /// that runs it.
    pub fn retarget_host_uses(&self, from: usize, to: usize, keep_cast: bool) {
        let first = self
            .journal
            .as_ref()
            .map_or(0, |journal| journal.mark.host_uses);
        let mut tables = self.tables.borrow_mut();
        let Some(host) = HostTables::get_mut(&mut tables.host) else {
            return;
        };
        for usage in &mut host.uses[first..] {
            let cast =
                matches!(usage.site, crate::typed::contract::UseSite::Cast(_));
            if usage.node == from && !(keep_cast && cast) {
                usage.node = to;
            }
        }
    }

    /// A node to rewrite.
    pub fn node_mut(&mut self, index: usize) -> RefMut<'_, hir::Node> {
        self.note(|tables, mark| {
            (index < mark.nodes)
                .then(|| Undo::Node(index, tables.nodes[index].clone()))
        });
        RefMut::map(self.tables.borrow_mut(), |tables| &mut tables.nodes[index])
    }

    /// A meaning to fill.
    pub fn meaning_mut(&mut self, index: usize) -> RefMut<'_, hir::Meaning> {
        self.note(|tables, mark| {
            (index < mark.meanings)
                .then(|| Undo::Meaning(index, tables.meanings[index].clone()))
        });
        RefMut::map(self.tables.borrow_mut(), |tables| {
            &mut tables.meanings[index]
        })
    }

    /// A slot to complete.
    pub fn slot_mut(&mut self, index: usize) -> RefMut<'_, hir::Slot> {
        self.note(|tables, mark| {
            (index < mark.slots)
                .then(|| Undo::SlotEntry(index, tables.slots[index].clone()))
        });
        RefMut::map(self.tables.borrow_mut(), |tables| &mut tables.slots[index])
    }

    /// A session meaning to fix.
    pub fn session_meaning_mut(
        &mut self,
        slot: usize,
    ) -> RefMut<'_, Option<hir::Type>> {
        self.note(|tables, mark| {
            (slot < mark.session_meanings).then(|| {
                Undo::SessionMeaning(
                    slot,
                    tables.session_meanings[slot].clone(),
                )
            })
        });
        RefMut::map(self.tables.borrow_mut(), |tables| {
            &mut tables.session_meanings[slot]
        })
    }

    /// Add a row to a dispatch table.
    pub fn push_row(&mut self, dispatch: usize, row: hir::DispatchRow) {
        self.note(|tables, mark| {
            (dispatch < mark.dispatch).then(|| {
                Undo::Rows(dispatch, tables.dispatch[dispatch].rows.len())
            })
        });
        if let (Some(written), hir::Implementation::Definition { index, .. }) =
            (&mut self.written_members, &row.target)
        {
            written.push(*index);
        }
        self.tables.borrow_mut().dispatch[dispatch].rows.push(row);
    }

    pub const fn slots(
        &self,
    ) -> &BTreeMap<(Origin, crate::token::Span), usize> {
        &self.slots
    }

    pub const fn shapes(&self) -> &BTreeMap<TypeName, (Origin, Shape)> {
        &self.shapes
    }

    pub const fn visible(&self) -> &BTreeMap<crate::token::Span, usize> {
        &self.visible
    }

    pub const fn source_modules(
        &self,
    ) -> &BTreeMap<Origin, Rc<crate::ast::Module>> {
        &self.source_modules
    }

    pub fn insert_slot(
        &mut self,
        key: (Origin, crate::token::Span),
        slot: usize,
    ) {
        let old = self.slots.insert(key.clone(), slot);
        self.note(|_, _| Some(Undo::Slot(key, old)));
    }

    pub fn insert_shape(&mut self, key: TypeName, shape: (Origin, Shape)) {
        let old = self.shapes.insert(key.clone(), shape);
        self.note(|_, _| Some(Undo::Shape(key, old)));
    }

    pub fn insert_visible(&mut self, site: crate::token::Span, slot: usize) {
        let old = self.visible.insert(site, slot);
        self.note(|_, _| Some(Undo::Visible(site, old)));
    }

    pub fn insert_source_module(
        &mut self,
        home: Origin,
        module: Rc<crate::ast::Module>,
    ) {
        let old = self.source_modules.insert(home.clone(), module);
        self.note(|_, _| Some(Undo::SourceModule(home, old)));
    }

    /// Every journaled write in reverse, then every table back to its
    /// mark; the mark, for the index's own collections.
    fn undo(&mut self, Journal { mark, undos }: Journal) -> Mark {
        let mut tables = self.tables.borrow_mut();
        for undo in undos.into_iter().rev() {
            if let Some(undo) = restore_table(&mut tables, undo) {
                match undo {
                    Undo::Slot(key, slot) => {
                        restore(&mut self.slots, key, slot);
                    }
                    Undo::Shape(key, shape) => {
                        restore(&mut self.shapes, key, shape);
                    }
                    Undo::Visible(key, slot) => {
                        restore(&mut self.visible, key, slot);
                    }
                    Undo::SourceModule(key, module) => {
                        restore(&mut self.source_modules, key, module);
                    }
                    Undo::Meaning(..)
                    | Undo::SessionMeaning(..)
                    | Undo::SlotEntry(..)
                    | Undo::Node(..)
                    | Undo::Rows(..) => {
                        unreachable!("table restorations were applied")
                    }
                }
            }
        }
        self.captured_sources.truncate(mark.captured_sources);
        truncate_tables(&mut tables, &mark);
        drop(tables);
        mark
    }
}

/// The original table writes are shared by source withdrawal and its pure plan.
/// An undo of the index's own collections is handed back unapplied.
fn restore_table(tables: &mut hir::Tables, undo: Undo) -> Option<Undo> {
    match undo {
        Undo::Meaning(index, meaning) => tables.meanings[index] = meaning,
        Undo::SessionMeaning(slot, value) => {
            tables.session_meanings[slot] = value;
        }
        Undo::SlotEntry(index, slot) => tables.slots[index] = slot,
        Undo::Node(index, node) => tables.nodes[index] = node,
        Undo::Rows(index, rows) => tables.dispatch[index].rows.truncate(rows),
        other @ (Undo::Slot(..)
        | Undo::Shape(..)
        | Undo::Visible(..)
        | Undo::SourceModule(..)) => return Some(other),
    }
    None
}
fn truncate_tables(tables: &mut hir::Tables, mark: &Mark) {
    let mut host = HostTables::get_mut(&mut tables.host);
    if let Some(host) = host.as_deref_mut() {
        host.targets.truncate(mark.host_targets);
    }
    tables.instantiations.truncate(mark.instantiations);
    if let Some(host) = host {
        host.uses.truncate(mark.host_uses);
        host.rows.truncate(mark.host_rows);
        host.checked.truncate(mark.host_checked);
    }
    tables.namespaces.truncate(mark.namespaces);
    tables.prelude_namespace = mark.prelude_namespace;
    tables.keys.truncate(mark.keys);
    tables.meanings.truncate(mark.meanings);
    tables.resource_cache.truncate(mark.meanings);
    tables.dispatch.truncate(mark.dispatch);
    tables.definitions.truncate(mark.definitions);
    tables.declarations.truncate(mark.declarations);
    tables.modules.truncate(mark.modules);
    tables.tests.truncate(mark.tests);
    tables.entries.truncate(mark.entries);
    tables.nodes.truncate(mark.nodes);
    tables.slots.truncate(mark.slots);
    tables.session_meanings.truncate(mark.session_meanings);
    tables.prepared.retain(|node, _| *node < mark.nodes);
}

impl Index {
    pub(crate) fn admission_preview(
        &self,
        journal: &Journal,
        copier: &crate::capture::copier::Copier,
    ) -> Result<crate::capture::copier::tables::TableCopy, crate::meter::RunBound>
    {
        use crate::capture::copier::tables::TableCopy;
        let mut preview = TableCopy(copier.tables(&self.tables())?);
        for undo in journal.undos.iter().rev() {
            copier.meter.work(1)?;
            let undo = match undo {
                Undo::Meaning(index, meaning) => {
                    Some(Undo::Meaning(*index, copier.meaning(meaning)?))
                }
                Undo::SessionMeaning(slot, value) => {
                    Some(Undo::SessionMeaning(
                        *slot,
                        value.as_ref().map(|ty| copier.ty(ty)).transpose()?,
                    ))
                }
                Undo::SlotEntry(index, slot) => {
                    Some(Undo::SlotEntry(*index, copier.slot(slot)?))
                }
                Undo::Node(index, node) => {
                    Some(Undo::Node(*index, copier.node(node)?))
                }
                Undo::Rows(index, rows) => Some(Undo::Rows(*index, *rows)),
                Undo::Slot(..)
                | Undo::Shape(..)
                | Undo::Visible(..)
                | Undo::SourceModule(..) => None,
            };
            if let Some(undo) = undo {
                if restore_table(&mut preview.0, undo).is_some() {
                    unreachable!("a planned table restoration");
                }
            }
        }
        truncate_tables(&mut preview.0, &journal.mark);
        Ok(preview)
    }
}

/// Put a map's entry back as it was: the old value, or no entry.
fn restore<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: Option<V>) {
    match value {
        Some(value) => {
            map.insert(key, value);
        }
        None => {
            map.remove(&key);
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod teardown_tests;
