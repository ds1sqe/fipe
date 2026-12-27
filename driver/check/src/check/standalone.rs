//! A fresh compiler-owned program and its independent trusted execution.
use crate::{
    ast::Module,
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    hir::{Assessment, Ingress},
    mir::Program,
    token::Span,
    value::Value,
    vm::{retained::visit_values, Fault, InputError, Machine},
};
use alloc::{rc::Rc, string::String, vec::Vec};
use core::{
    cell::Cell,
    ops::{Deref, DerefMut},
};

/// The transport a native backend needs for a checked standalone program.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeRoute {
    /// No Host reply can carry a resource or a packed value.
    Ordinary,
    /// Every reached Host declaration is a data member of the route.
    Data,
    /// Resource meanings appear only at closed positions. The program pays
    /// the full resource price.
    Carried,
}

/// A standalone source checked and compiled together. Access to the raw MIR
/// transfers responsibility for its mutable tables to the caller.
#[derive(Debug)]
pub struct Standalone {
    program: Program,
    #[doc(hidden)]
    pub assessment: Cell<Option<Assessment>>,
    escaped: Cell<bool>,
    marked: bool,
    native_route: Cell<Option<(&'static [&'static str], bool)>>,
}

impl Standalone {
    /// Check and compile a file in its module context.
    ///
    /// # Errors
    /// The located diagnostics from whole-file checking.
    pub fn check(
        module: &Module,
        declarations: &Declarations,
        files: &[(String, Module)],
        options: check::Options,
        home: Option<&str>,
    ) -> Result<Self, Vec<check::Error>> {
        let unit = check::check_at(module, declarations, files, options, home)?;
        Ok(Self::compiled(&unit))
    }

    /// Check and compile `module` over one prepared library and the
    /// program's own file modules; a file whose stem names a prepared
    /// source is refused at offset 0.
    ///
    /// # Errors
    /// The located diagnostics from whole-file checking, or the refusal
    /// of a file that would shadow a prepared source.
    pub fn check_prepared(
        module: &Module,
        prepared: &crate::resolve::sources::Prepared,
        files: &[(String, Module)],
        options: check::Options,
        home: Option<&str>,
    ) -> Result<Self, Vec<check::Error>> {
        let unit = check::check_prepared_files_at(
            module, prepared, files, options, home,
        )?;
        Ok(Self::compiled(&unit))
    }

    fn compiled(unit: &crate::hir::Unit) -> Self {
        Self {
            marked: unit.tables().has_resources,
            native_route: Cell::new(None),
            program: crate::check::program(unit),
            assessment: Cell::new(unit.assessment),
            escaped: Cell::new(false),
        }
    }

    /// Consume the checked owner and return the usual mutable MIR.
    #[must_use]
    pub fn into_program(self) -> Program {
        self.program
    }

    /// Inspect the program under a table read borrow. A caller keeping a
    /// mutable table handle beyond this scope invalidates the pricing proof.
    pub fn inspect<T>(&self, read: impl FnOnce(&Program) -> T) -> T {
        let proof = self.assessment.take();
        let _tables = self.program.tables.borrow();
        let result = read(&self.program);
        if !self.escaped.get()
            && Rc::strong_count(&self.program.tables) == 1
            && Rc::weak_count(&self.program.tables) == 0
        {
            self.assessment.set(proof);
        }
        result
    }

    /// Inspect the program for a backend whose input and replies use data
    /// transport. The refusal identifies the source namespace and byte span.
    ///
    /// # Errors
    /// A marked header and an open or unproved transport position.
    pub fn for_native<T>(
        &self,
        members: &'static [&'static str],
        emit: impl FnOnce(&Program) -> T,
    ) -> Result<T, (usize, Span)> {
        match self.native_route(members)? {
            NativeRoute::Ordinary | NativeRoute::Data => Ok(self.inspect(emit)),
            NativeRoute::Carried => Err(self.refusal()),
        }
    }

    /// Classify the program for a native backend whose data members are
    /// `members` (`namespace.label` keys). The verdict for one member table
    /// is cached.
    ///
    /// # Errors
    /// The source namespace and byte span of an open or unproved transport
    /// position, or of a data position the members do not cover.
    pub fn native_route(
        &self,
        members: &'static [&'static str],
    ) -> Result<NativeRoute, (usize, Span)> {
        if !self.marked && !self.program.tables.borrow().has_resources {
            return Ok(NativeRoute::Ordinary);
        }
        match self.assessment.get().map(|proof| proof.ingress) {
            Some(Ingress::Ordinary) => Ok(NativeRoute::Ordinary),
            Some(Ingress::Data) if self.data_route(members) => {
                Ok(NativeRoute::Data)
            }
            Some(Ingress::Carried) => Ok(NativeRoute::Carried),
            _ => Err(self.refusal()),
        }
    }

    fn refusal(&self) -> (usize, Span) {
        self.assessment.get().map_or_else(
            || {
                let tables = self.program.tables.borrow();
                let node =
                    &tables.nodes[self.program.bodies[self.program.main].node];
                (node.namespace, node.span)
            },
            |proof| (proof.namespace, proof.span),
        )
    }

    fn data_route(&self, members: &'static [&'static str]) -> bool {
        if let Some((prior, supported)) = self.native_route.get() {
            if core::ptr::eq(prior, members) {
                return supported;
            }
        }
        let supported = crate::capture::resources::data_members(
            &self.program.tables.borrow(),
            members,
        );
        self.native_route.set(Some((members, supported)));
        supported
    }

    /// Run with arbitrary Host values. Open ingress pays the full resource price.
    pub fn with_machine<T>(
        &self,
        budget: Option<u64>,
        drive: impl FnOnce(&Program, &mut Execution<'_>) -> T,
    ) -> T {
        self.execution(budget, false, drive)
    }

    /// Run with a data reply transport. When the proof relies on this transport,
    /// its reply gate admits only scalars, ordinary records and containers.
    pub fn with_data_machine<T>(
        &self,
        budget: Option<u64>,
        drive: impl FnOnce(&Program, &mut Execution<'_>) -> T,
    ) -> T {
        self.execution(budget, true, drive)
    }

    fn execution<T>(
        &self,
        budget: Option<u64>,
        data: bool,
        drive: impl FnOnce(&Program, &mut Execution<'_>) -> T,
    ) -> T {
        let mode = self.assessment.get().map(|proof| proof.ingress);
        self.inspect(|program| {
            let mut machine = Machine::new(budget);
            let data = data && mode == Some(Ingress::Data);
            machine.ordinary_resources =
                data || mode == Some(Ingress::Ordinary);
            drive(
                program,
                &mut Execution {
                    program,
                    machine,
                    data,
                },
            )
        })
    }
}

impl Deref for Standalone {
    type Target = Program;
    fn deref(&self) -> &Program {
        self.escaped.set(true);
        self.assessment.set(None);
        &self.program
    }
}
impl DerefMut for Standalone {
    fn deref_mut(&mut self) -> &mut Program {
        self.escaped.set(true);
        self.assessment.set(None);
        &mut self.program
    }
}

/// A fresh machine tied to one standalone program and reply transport.
pub struct Execution<'a> {
    program: &'a Program,
    #[doc(hidden)]
    pub machine: Machine,
    data: bool,
}
impl Execution<'_> {
    /// Start at main, optionally applying its last line to input.
    ///
    /// # Errors
    /// Input supplied to a line without exactly one open spot.
    pub fn start(
        &mut self,
        input: Option<Value>,
    ) -> Result<Outcome<Result<Value, Fault>>, InputError> {
        match input {
            None => Ok(self.machine.run(self.program)),
            Some(input) => self.machine.run_with_input(self.program, input),
        }
    }
    /// Deliver a reply to the pending call.
    pub fn reply(&mut self, mut reply: Reply) -> Outcome<Result<Value, Fault>> {
        if self.data {
            if let Reply::Value(Ok(value)) = &reply {
                let meter = Rc::new(crate::capture::resources::local_meter());
                if visit_values(value, &meter, |part| {
                    if matches!(
                        part,
                        Value::Resource(_)
                            | Value::Function(_)
                            | Value::Meaning(_)
                            | Value::Packed(_)
                    ) {
                        Err(crate::meter::RunError::InvalidReply)
                    } else {
                        Ok(())
                    }
                })
                .is_err()
                {
                    let refusal = "the reply exceeds the data transport";
                    let refusal = Reply::Value(Err(refusal.into()));
                    let refused = core::mem::replace(&mut reply, refusal);
                    if let Reply::Value(Ok(value)) = refused {
                        value.release();
                    }
                }
            }
        }
        self.machine.reply(self.program, reply)
    }
    /// Observed main lines and their values.
    #[must_use]
    pub fn lines(&self) -> &[(usize, Value)] {
        self.machine.lines()
    }
    /// VM fuel used so far.
    #[must_use]
    pub const fn charged(&self) -> u64 {
        self.machine.charged()
    }
    /// Project a witness from the frozen result of the pending call.
    ///
    /// # Errors
    /// The path is absent, has no resource witness or exceeds the budget.
    pub fn pending_resource_type_at(
        &mut self,
        path: &[crate::value::resource::ResourceStep],
    ) -> Result<
        crate::value::resource::ResourceType,
        crate::value::resource::ResourceError,
    > {
        self.machine.pending_resource_type_at(path)
    }
}
