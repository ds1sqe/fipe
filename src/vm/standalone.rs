//! A fresh compiler-owned program and its independent trusted execution.
use super::{Fault, InputError, Machine};
use crate::{
    ast::Module,
    check,
    compile::resources::{Assessment, Ingress},
    decl::Declarations,
    embed::{Outcome, Reply},
    mir::Program,
    token::Span,
    value::Value,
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
    assessment: Cell<Option<Assessment>>,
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
        prepared: &crate::library::Prepared,
        files: &[(String, Module)],
        options: check::Options,
        home: Option<&str>,
    ) -> Result<Self, Vec<check::Error>> {
        if let Some((stem, _)) = files
            .iter()
            .find(|(stem, _)| prepared.sources().any(|(name, _)| name == stem))
        {
            return Err(alloc::vec![check::Error::FileResolve {
                stem: stem.clone(),
                error: crate::resolve::Error {
                    span: Span::default(),
                    reason: crate::resolve::Reason::Duplicate {
                        first: Span::default(),
                    },
                },
            }]);
        }
        let unit = check::check_prepared_files_at(
            module, prepared, files, options, home,
        )?;
        Ok(Self::compiled(&unit))
    }

    fn compiled(unit: &crate::ir::Unit) -> Self {
        Self {
            marked: unit.tables().has_resources,
            native_route: Cell::new(None),
            program: crate::compile::compile(unit),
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
        let supported = crate::compile::resources::data_members(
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
    machine: Machine,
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
                let meter = Rc::new(crate::compile::resources::local_meter());
                if super::admission::visit_values(value, &meter, |part| {
                    if matches!(
                        part,
                        Value::Resource(_)
                            | Value::Function(_)
                            | Value::Meaning(_)
                            | Value::Packed(_)
                    ) {
                        Err(crate::admission::RunError::InvalidReply)
                    } else {
                        Ok(())
                    }
                })
                .is_err()
                {
                    reply = Reply::Value(Err(
                        "the reply exceeds the data transport".into(),
                    ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        embed::Outcome::{Done, Request},
        value::{
            resource::{ResourceDomain, ResourceStep},
            Prelude, Reason,
        },
    };

    fn checked(source: &str) -> Standalone {
        let mut header = Declarations::new();
        for &(name, text) in crate::library::time::DECLARATIONS {
            header.module(name, text).unwrap();
        }
        header
            .module("api", "use time_types.Instant\npub clock: Instant")
            .unwrap();
        Standalone::check(
            &crate::parse::parse(crate::lex::lex(source)).unwrap(),
            &header,
            &[],
            check::Options::default(),
            None,
        )
        .unwrap()
    }

    const NOW: &str = "use time_effects\ntime_effects.monotonic_now ()";
    const IN_OK: &[ResourceStep] = &[ResourceStep::Field {
        constructor: 0,
        field: 0,
    }];

    #[test]
    fn nested_instant_pays_for_projection_and_reply_at_the_exact_budget() {
        for budget in [147, 189, 190] {
            let code = checked(NOW);
            assert!(code.for_native(&[], |_| ()).is_err());
            code.with_data_machine(Some(budget), |program, vm| {
                let outcome = vm.start(None).unwrap();
                if budget == 147 {
                    assert!(matches!(
                        outcome,
                        Done(Err(Fault {
                            reason: Reason::Budget,
                            ..
                        }))
                    ));
                } else {
                    assert!(matches!(outcome, Request(_)));
                    assert_eq!(vm.charged(), 148);
                    let ty = vm.pending_resource_type_at(IN_OK).unwrap();
                    assert_eq!(vm.charged(), 161);
                    let value = ResourceDomain::new()
                        .issue(&ty, Rc::from(&b"clock"[..]));
                    let ok = Prelude::new(&program.tables.borrow()).ok(value);
                    let result = vm.reply(Reply::Value(Ok(ok.clone())));
                    if budget == 190 {
                        assert_eq!(result, Done(Ok(ok)));
                    } else {
                        assert!(matches!(
                            result,
                            Done(Err(Fault {
                                reason: Reason::Budget,
                                ..
                            }))
                        ));
                    }
                }
                assert_eq!(vm.charged(), budget);
            });
        }
    }

    #[test]
    fn rebuilt_resource_calls_reject_foreign_stamps_and_malformed_values() {
        let source = "use api\napi.clock";
        let original = checked(source);
        let foreign = original.with_machine(None, |_, vm| {
            assert!(matches!(vm.start(None).unwrap(), Request(_)));
            let ty = vm.pending_resource_type_at(&[]).unwrap();
            ResourceDomain::new().issue(&ty, Rc::from(&b"old"[..]))
        });
        for supplied in [foreign, Value::Int(1)] {
            let rebuilt = checked(source);
            assert!(rebuilt.for_native(&[], |_| ()).is_err());
            rebuilt.with_machine(None, |_, vm| {
                assert!(matches!(vm.start(None).unwrap(), Request(_)));
                assert!(matches!(
                    vm.reply(Reply::Value(Ok(supplied))),
                    Done(Err(_))
                ));
            });
        }
    }

    #[test]
    fn host_result_with_a_function_field_needs_full_pricing() {
        let mut header = Declarations::new();
        header
            .module(
                "api",
                "pub type resource Table
pub type Holder { pub f: Integer -> Integer }
pub type Wrap<T> { pub value: T }
pub get: () -> Holder
pub wrapped: () -> Wrap<Holder>
pub generic: () -> Wrap<Integer -> Integer>",
            )
            .unwrap();
        for source in [
            "use api\napi.get ()",
            "use api\napi.wrapped ()",
            "use api\napi.generic ()",
        ] {
            let code = Standalone::check(
                &crate::parse::parse(crate::lex::lex(source)).unwrap(),
                &header,
                &[],
                check::Options::default(),
                None,
            )
            .unwrap();
            assert_eq!(
                code.assessment.get().unwrap().ingress,
                Ingress::Unknown,
                "{source}"
            );
            assert!(code.for_native(&[], |_| ()).is_err(), "{source}");
            code.with_machine(None, |_, vm| {
                assert!(!vm.machine.ordinary_resources, "{source}");
            });
        }
    }

    #[test]
    fn carried_routes_natively_but_for_native_still_refuses_it() {
        const MEMBERS: &[&str] = &["time_effects.wall_now"];
        let unused = "f: time_types.Instant -> Integer = _ => 1\n1";
        for source in [NOW, unused] {
            let code = checked(source);
            let proof = code.assessment.get().unwrap();
            assert_eq!(proof.ingress, Ingress::Carried, "{source}");
            assert_eq!(code.native_route(MEMBERS), Ok(NativeRoute::Carried));
            assert_eq!(
                code.for_native(MEMBERS, |_| ()),
                Err((proof.namespace, proof.span)),
                "{source}"
            );
            // Refused at the main line, as before the Carried class.
            let main = code.inspect(|program| {
                let tables = program.tables.borrow();
                let node = &tables.nodes[program.bodies[program.main].node];
                (node.namespace, node.span)
            });
            assert_eq!((proof.namespace, proof.span), main, "{source}");
        }
        assert_eq!(
            checked("1 + 2").native_route(MEMBERS),
            Ok(NativeRoute::Ordinary)
        );
        let open = checked("f = x => x\nf");
        assert!(open.native_route(MEMBERS).is_err());
        assert_eq!(
            open.native_route(MEMBERS).err(),
            open.for_native(MEMBERS, |_| ()).err()
        );
    }

    #[test]
    fn carried_pays_the_full_price_as_before() {
        // Before Carried this program was Unknown, and both machines charged
        // the full price pinned by the data machine test above.
        let code = checked(NOW);
        code.with_machine(None, |program, vm| {
            assert!(!vm.machine.ordinary_resources);
            assert!(matches!(vm.start(None).unwrap(), Request(_)));
            assert_eq!(vm.charged(), 148);
            let ty = vm.pending_resource_type_at(IN_OK).unwrap();
            assert_eq!(vm.charged(), 161);
            let value =
                ResourceDomain::new().issue(&ty, Rc::from(&b"clock"[..]));
            let ok = Prelude::new(&program.tables.borrow()).ok(value);
            assert_eq!(vm.reply(Reply::Value(Ok(ok.clone()))), Done(Ok(ok)));
            assert_eq!(vm.charged(), 190);
        });
    }

    #[test]
    fn check_prepared_composes_files_after_the_library_and_refuses_shadowing() {
        let prepared = crate::library::prepare_bound(
            crate::library::SOURCES,
            &["std"],
            &Declarations::new(),
            crate::library::Limits {
                modules: 4,
                source_bytes: usize::MAX,
            },
            &[],
        )
        .unwrap();
        let parse =
            |text: &str| crate::parse::parse(crate::lex::lex(text)).unwrap();
        let main = parse("use std.path\nuse helper\npath.parse helper.text | { Ok p => path.components p, Err _ => [] }");
        let files = [(String::from("helper"), parse("pub text = \"a/b\""))];
        let code = Standalone::check_prepared(
            &main,
            &prepared,
            &files,
            check::Options::default(),
            None,
        )
        .unwrap();
        assert!(code.for_native(&[], |_| ()).is_ok());
        let shadow = [(String::from("std.path"), parse("pub x = 1"))];
        let refused = Standalone::check_prepared(
            &main,
            &prepared,
            &shadow,
            check::Options::default(),
            None,
        )
        .unwrap_err();
        assert!(matches!(
            refused.as_slice(),
            [check::Error::FileResolve { stem, error }]
                if stem == "std.path" && error.span == Span::default()
        ));
    }

    #[test]
    fn escaping_the_tables_invalidates_only_that_artifact() {
        let code = checked("1 + 2");
        assert!(code.for_native(&[], |_| ()).is_ok());
        drop(code.inspect(|program| Rc::clone(&program.tables)));
        assert!(code.for_native(&[], |_| ()).is_err());
        assert!(code.native_route(&[]).is_err());
        code.with_machine(None, |_, vm| {
            assert!(!vm.machine.ordinary_resources);
        });
        let rebuilt = checked("1 + 2");
        rebuilt
            .with_machine(None, |_, vm| assert!(vm.machine.ordinary_resources));
    }
}
