//! Checked declarations and handlers for the selected facets.
#[cfg(feature = "native-io")]
use super::native_io;
use super::time::TimeReply;
use super::Span;
use super::Value;
use super::{
    CheckedMachine, InterfaceLimits, Profile, ProfileLimits, Rc, Refusal,
};
use fipe::admission::{Entry as Handler, Transport};
use fipe::value::resource::{ResourceStep, ResourceType};
use fipe::{admission::Interface, decl::Declarations};

/// Canonical facets installed in a context. `None` omits a facet entirely.
///
/// Declarations are registered in the order `time_types`, `time_effects`,
/// `io_types`, `io_effects`, `app.work`, `app.data`, skipping unselected
/// facets. A selected facet installs its complete declarations; only selected,
/// implemented members get entries. A reachable member without an entry
/// refuses before any host call. Io and work require `native-io`, data
/// requires `data`; selecting an uncompiled facet is a construction error in
/// every build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection<'a> {
    /// `Some(TimeGroups::default())` installs time declarations without entries.
    pub time: Option<TimeGroups>,
    /// `Some(IoGroups::default())` installs io declarations without entries.
    pub io: Option<IoGroups>,
    /// Legacy work members to omit; `Some(Withheld(&[]))` enters all of them.
    pub work: Option<Withheld<'a>>,
    /// Legacy data members to omit; `Some(Withheld(&[]))` enters all of them.
    pub data: Option<Withheld<'a>>,
}
pub use crate::time::TimeGroups;
/// Io effect groups, independent of declaration installation.
///
/// `write_all` and `read_exact` have no entry yet: whatever the groups, a
/// reachable one refuses before any host call or accounting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoGroups {
    /// `read`, `write`, `flush` and `budget`.
    pub streams: bool,
    /// `stdin`, `stdout` and `stderr`.
    pub standard: bool,
}
/// Bare labels withheld from a selected legacy work or data facet.
///
/// These labels never withhold members of another facet, including time.
/// Unknown labels have no effect, as in [`super::Context::withholding`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Withheld<'a>(pub &'a [&'a str]);

impl Selection<'_> {
    pub(super) const fn validate(&self) -> Result<(), Refusal> {
        if self.io.is_some() && !cfg!(feature = "native-io") {
            return Err(Refusal::Selection("io requires native-io"));
        }
        if self.work.is_some() && !cfg!(feature = "native-io") {
            return Err(Refusal::Selection("app.work requires native-io"));
        }
        if self.data.is_some() && !cfg!(feature = "data") {
            return Err(Refusal::Selection("app.data requires data"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkOp {
    File,
    Stream,
    StartRead,
    StartStreamRead,
    Wait,
    View,
    StartReadInto,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataOp {
    Record,
    Field,
    Read,
    Write,
    Schema,
    RequestSchema,
    RequestField,
    ReadSchema,
    Get,
    Set,
    Load,
    Store,
    FetchAdd,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimeOp {
    MonotonicNow,
    Elapsed,
    WallNow,
    Sleep,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IoOp {
    Read,
    Write,
    Flush,
    Stdin,
    Stdout,
    Stderr,
    Budget,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Time(TimeOp),
    Work(WorkOp),
    Data(DataOp),
    Io(IoOp),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Inline,
    Attempt,
    Delivery,
}
impl Op {
    // The same closed table creates entries and classifies pending requests.
    // `write_all` and `read_exact` have no rows yet, so a reachable one
    // refuses before calls or accounting.
    const MEMBERS: &'static [(&'static str, &'static str, Self)] = &[
        (
            "time_effects",
            "monotonic_now",
            Self::Time(TimeOp::MonotonicNow),
        ),
        ("time_effects", "elapsed", Self::Time(TimeOp::Elapsed)),
        ("time_effects", "wall_now", Self::Time(TimeOp::WallNow)),
        ("time_effects", "sleep", Self::Time(TimeOp::Sleep)),
        ("app.work", "file", Self::Work(WorkOp::File)),
        ("app.work", "stream", Self::Work(WorkOp::Stream)),
        ("app.work", "start_read", Self::Work(WorkOp::StartRead)),
        (
            "app.work",
            "start_stream_read",
            Self::Work(WorkOp::StartStreamRead),
        ),
        ("app.work", "wait", Self::Work(WorkOp::Wait)),
        ("app.work", "view", Self::Work(WorkOp::View)),
        (
            "app.work",
            "start_read_into",
            Self::Work(WorkOp::StartReadInto),
        ),
        ("app.data", "record", Self::Data(DataOp::Record)),
        ("app.data", "field", Self::Data(DataOp::Field)),
        ("app.data", "read", Self::Data(DataOp::Read)),
        ("app.data", "write", Self::Data(DataOp::Write)),
        ("app.data", "schema", Self::Data(DataOp::Schema)),
        (
            "app.data",
            "request_schema",
            Self::Data(DataOp::RequestSchema),
        ),
        (
            "app.data",
            "request_field",
            Self::Data(DataOp::RequestField),
        ),
        ("app.data", "read_schema", Self::Data(DataOp::ReadSchema)),
        ("app.data", "get", Self::Data(DataOp::Get)),
        ("app.data", "set", Self::Data(DataOp::Set)),
        ("app.data", "load", Self::Data(DataOp::Load)),
        ("app.data", "store", Self::Data(DataOp::Store)),
        ("app.data", "fetch_add", Self::Data(DataOp::FetchAdd)),
        ("io_effects", "read", Self::Io(IoOp::Read)),
        ("io_effects", "write", Self::Io(IoOp::Write)),
        ("io_effects", "flush", Self::Io(IoOp::Flush)),
        ("io_effects", "stdin", Self::Io(IoOp::Stdin)),
        ("io_effects", "stdout", Self::Io(IoOp::Stdout)),
        ("io_effects", "stderr", Self::Io(IoOp::Stderr)),
        ("io_effects", "budget", Self::Io(IoOp::Budget)),
    ];
    pub(super) fn lookup(namespace: &str, label: &str) -> Option<Self> {
        Self::MEMBERS.iter().find_map(|(ns, name, op)| {
            (*ns == namespace && *name == label).then_some(*op)
        })
    }
    pub(super) const fn class(self) -> Class {
        match self {
            Self::Time(TimeOp::Sleep)
            | Self::Work(
                WorkOp::StartRead
                | WorkOp::StartStreamRead
                | WorkOp::StartReadInto,
            ) => Class::Attempt,
            Self::Time(_) | Self::Work(WorkOp::Wait) | Self::Data(_) => {
                Class::Delivery
            }
            Self::Work(WorkOp::File | WorkOp::Stream | WorkOp::View)
            | Self::Io(_) => Class::Inline,
        }
    }
}
/// The private call description every `app.work`/`app.data` entry returns.
/// The execution's router applies it to the Host and answers with a result
/// or a wait.
pub(super) struct Call {
    pub(super) op: Op,
    pub(super) time_reply: Option<TimeReply>,
    #[cfg(feature = "native-io")]
    pub(super) io_reply: Option<super::io::IoReply>,
    pub(super) arguments: Vec<Value>,
    /// The pending result's resource type, read through the `Invocation`.
    pub(super) witness: Option<ResourceType>,
    pub(super) namespace_index: usize,
    pub(super) span: Span,
}
pub(super) type Machine = CheckedMachine<'static, (), Call>;
pub(super) type WorkProfile = Profile<'static, (), Call>;

pub(super) fn declarations(selection: &Selection<'_>) -> Declarations {
    let mut declarations = Declarations::new();
    if selection.time.is_some() {
        for &(namespace, text) in fipe::library::time::DECLARATIONS {
            declarations.module(namespace, text).unwrap();
        }
    }
    if selection.io.is_some() {
        for &(namespace, text) in fipe::library::io::DECLARATIONS {
            declarations.module(namespace, text).unwrap();
        }
    }
    #[cfg(feature = "native-io")]
    if selection.work.is_some() {
        declarations.module("app.work", native_io::API).unwrap();
    }
    #[cfg(feature = "data")]
    if selection.data.is_some() {
        declarations.module("app.data", crate::data::API).unwrap();
    }
    declarations
}
/// Entries and pass classification come from the same closed operation table.
/// Core refuses reachable unentered members before dispatch.
pub(super) fn profile(
    declarations: &Declarations,
    selection: &Selection<'_>,
) -> Rc<WorkProfile> {
    let interface =
        Interface::check(declarations, &[], InterfaceLimits::default())
            .unwrap();
    let entries = interface
        .members()
        .iter()
        .enumerate()
        .filter_map(|(selector, source)| {
            let fipe::resolve::Origin::Host(namespace) = &source.member.origin
            else {
                return None;
            };
            let label = source.member.name.as_str();
            if !source.member.provider {
                return None;
            }
            let op = Op::lookup(namespace.as_str(), label)?;
            let selected = match op {
                Op::Time(TimeOp::MonotonicNow | TimeOp::Elapsed) => {
                    selection.time?.monotonic
                }
                Op::Time(TimeOp::WallNow) => selection.time?.wall,
                Op::Time(TimeOp::Sleep) => selection.time?.timer,
                Op::Work(_) => !selection.work?.0.contains(&label),
                Op::Data(_) => !selection.data?.0.contains(&label),
                Op::Io(IoOp::Stdin | IoOp::Stdout | IoOp::Stderr) => {
                    selection.io?.standard
                }
                Op::Io(_) => selection.io?.streams,
            };
            if !selected {
                return None;
            }
            Some(Handler::new(
                interface.provider(selector)?,
                Transport::Value,
                move |(), #[allow(unused_mut, unused_variables)] mut call| {
                    Call {
                        op,
                        time_reply: matches!(op, Op::Time(_))
                            .then(|| {
                                TimeReply::new(
                                    &call,
                                    op == Op::Time(TimeOp::Sleep),
                                )
                            })
                            .flatten(),
                        #[cfg(feature = "native-io")]
                        io_reply: match op {
                            Op::Io(op) => {
                                super::io::IoReply::new(&call, op == IoOp::Read)
                            }
                            _ => None,
                        },
                        arguments: call.arguments().to_vec(),
                        witness: match op {
                            Op::Time(TimeOp::MonotonicNow)
                            | Op::Io(
                                IoOp::Stdin
                                | IoOp::Stdout
                                | IoOp::Stderr
                                | IoOp::Budget,
                            ) => call
                                .pending_resource_type_at(&[
                                    ResourceStep::Field {
                                        constructor: 0,
                                        field: 0,
                                    },
                                ])
                                .ok(),
                            Op::Time(TimeOp::Elapsed) => {
                                ResourceType::registered(
                                    call.tables(),
                                    "time_types",
                                    "Instant",
                                )
                                .ok()
                            }
                            Op::Io(_) => ResourceType::registered(
                                call.tables(),
                                "io_types",
                                "Budget",
                            )
                            .ok(),
                            _ => call.pending_resource_type().ok(),
                        },
                        namespace_index: call.namespace(),
                        span: call.site(),
                    }
                },
            ))
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_keep_the_original_pass_allowances() {
        let rows = [
            (Op::Time(TimeOp::MonotonicNow), Class::Delivery),
            (Op::Time(TimeOp::Elapsed), Class::Delivery),
            (Op::Time(TimeOp::WallNow), Class::Delivery),
            (Op::Time(TimeOp::Sleep), Class::Attempt),
            (Op::Work(WorkOp::File), Class::Inline),
            (Op::Work(WorkOp::Stream), Class::Inline),
            (Op::Work(WorkOp::View), Class::Inline),
            (Op::Work(WorkOp::StartRead), Class::Attempt),
            (Op::Work(WorkOp::StartStreamRead), Class::Attempt),
            (Op::Work(WorkOp::StartReadInto), Class::Attempt),
            (Op::Work(WorkOp::Wait), Class::Delivery),
            (Op::Data(DataOp::Record), Class::Delivery),
            (Op::Data(DataOp::Field), Class::Delivery),
            (Op::Data(DataOp::Read), Class::Delivery),
            (Op::Data(DataOp::Write), Class::Delivery),
            (Op::Data(DataOp::Schema), Class::Delivery),
            (Op::Data(DataOp::RequestSchema), Class::Delivery),
            (Op::Data(DataOp::RequestField), Class::Delivery),
            (Op::Data(DataOp::ReadSchema), Class::Delivery),
            (Op::Data(DataOp::Get), Class::Delivery),
            (Op::Data(DataOp::Set), Class::Delivery),
            (Op::Data(DataOp::Load), Class::Delivery),
            (Op::Data(DataOp::Store), Class::Delivery),
            (Op::Data(DataOp::FetchAdd), Class::Delivery),
            (Op::Io(IoOp::Read), Class::Inline),
            (Op::Io(IoOp::Write), Class::Inline),
            (Op::Io(IoOp::Flush), Class::Inline),
            (Op::Io(IoOp::Stdin), Class::Inline),
            (Op::Io(IoOp::Stdout), Class::Inline),
            (Op::Io(IoOp::Stderr), Class::Inline),
            (Op::Io(IoOp::Budget), Class::Inline),
        ];
        assert_eq!(rows.len(), Op::MEMBERS.len());
        for (op, class) in rows {
            assert_eq!(op.class(), class, "{op:?}");
            assert_eq!(Op::MEMBERS.iter().filter(|row| row.2 == op).count(), 1);
        }
        assert_eq!(Op::lookup("other", "start_read"), None);
        assert_eq!(Op::lookup("app.work", "unknown"), None);
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;
    use crate::work::{Context, RunError, RunLimits};
    use fipe::embed::Outcome;

    // Exhaustive independently of the registry table: a new enum variant also
    // needs an expected canonical member here before this test can compile.
    fn expected(op: Op) -> (&'static str, &'static str, &'static str) {
        match op {
            Op::Time(op) => ("time_effects", match op {
                TimeOp::MonotonicNow => "monotonic_now", TimeOp::Elapsed => "elapsed", TimeOp::WallNow => "wall_now", TimeOp::Sleep => "sleep",
            }, match op {
                TimeOp::MonotonicNow => "time.monotonic_now ()", TimeOp::Elapsed => "time.now () | { Ok a => time.elapsed a a, Err e => Err e }", TimeOp::WallNow => "time.wall_now ()", TimeOp::Sleep => "time.sleep (time.Duration 0)",
            }),
            Op::Work(op) => ("app.work", match op {
                WorkOp::File => "file",
                WorkOp::Stream => "stream",
                WorkOp::StartRead => "start_read",
                WorkOp::StartStreamRead => "start_stream_read",
                WorkOp::Wait => "wait",
                WorkOp::View => "view",
                WorkOp::StartReadInto => "start_read_into",
            }, match op {
                WorkOp::File => "work.file \"f\"",
                WorkOp::Stream => "work.stream \"s\"",
                WorkOp::StartRead => "work.start_read (work.file \"f\")",
                WorkOp::StartStreamRead => "work.start_stream_read (work.stream \"s\")",
                WorkOp::Wait => "work.wait (work.start_read (work.file \"f\"))",
                WorkOp::View => "work.view \"v\"",
                WorkOp::StartReadInto => "work.start_read_into (work.file \"f\") (work.view \"v\")",
            }),
            Op::Data(op) => ("app.data", match op {
                DataOp::Record => "record",
                DataOp::Field => "field",
                DataOp::Read => "read",
                DataOp::Write => "write",
                DataOp::Schema => "schema",
                DataOp::RequestSchema => "request_schema",
                DataOp::RequestField => "request_field",
                DataOp::ReadSchema => "read_schema",
                DataOp::Get => "get",
                DataOp::Set => "set",
                DataOp::Load => "load",
                DataOp::Store => "store",
                DataOp::FetchAdd => "fetch_add",
            }, match op {
                DataOp::Record => "data.record \"r\"",
                DataOp::Field => "data.field (data.record \"r\") \"counter\"",
                DataOp::Read => "data.read (data.field (data.record \"r\") \"counter\")",
                DataOp::Write => "data.write (data.field (data.record \"r\") \"counter\") 1",
                DataOp::Schema => "data.schema (data.record \"r\")",
                DataOp::RequestSchema => "data.request_schema (data.record \"r\")",
                DataOp::RequestField => "data.request_field (data.field (data.record \"r\") \"counter\")",
                DataOp::ReadSchema => "data.read_schema (data.schema (data.record \"r\")) \"counter\"",
                DataOp::Get => "data.get (data.record \"r\")",
                DataOp::Set => "data.set (data.record \"r\") 1",
                DataOp::Load => "data.load (data.record \"r\")",
                DataOp::Store => "data.store (data.record \"r\") 1",
                DataOp::FetchAdd => "data.fetch_add (data.record \"r\") 1",
            }),
            Op::Io(op) => ("io_effects", match op {
                IoOp::Read => "read",
                IoOp::Write => "write",
                IoOp::Flush => "flush",
                IoOp::Stdin => "stdin",
                IoOp::Stdout => "stdout",
                IoOp::Stderr => "stderr",
                IoOp::Budget => "budget",
            // These contexts select no io; tests/engine_io.rs runs them.
            }, ""),
        }
    }

    fn context(time: bool) -> Context {
        let mut imports = String::new();
        if time {
            imports.push_str("use std.time\n");
        }
        if cfg!(feature = "native-io") {
            imports.push_str("use app.work\n");
        }
        if cfg!(feature = "data") {
            imports.push_str("use app.data\n");
        }
        Context::new(
            &Selection {
                time: time.then_some(TimeGroups {
                    monotonic: true,
                    wall: true,
                    timer: time,
                }),
                io: None,
                work: cfg!(feature = "native-io").then_some(Withheld(&[])),
                data: cfg!(feature = "data").then_some(Withheld(&[])),
            },
            fipe::library::time::SOURCES,
            &imports,
        )
        .unwrap()
    }

    #[test]
    fn registry_and_profiles_have_exactly_the_selected_members() {
        for time in [false, true] {
            let context = context(time);
            let members = context.profile.interface().members();
            let mut actual: Vec<_> = members
                .iter()
                .filter_map(|member| {
                    let fipe::resolve::Origin::Host(namespace) =
                        &member.member.origin
                    else {
                        return None;
                    };
                    member.member.provider.then_some((
                        namespace.as_str(),
                        member.member.name.as_str(),
                    ))
                })
                .collect();
            let mut expected_members = if time {
                vec![
                    ("time_effects", "monotonic_now"),
                    ("time_effects", "elapsed"),
                    ("time_effects", "wall_now"),
                    ("time_effects", "sleep"),
                ]
            } else {
                vec![]
            };
            if cfg!(feature = "native-io") {
                expected_members.extend(
                    [
                        "file",
                        "stream",
                        "start_read",
                        "start_stream_read",
                        "wait",
                        "view",
                        "start_read_into",
                    ]
                    .map(|label| ("app.work", label)),
                );
            }
            if cfg!(feature = "data") {
                expected_members.extend(
                    [
                        "record",
                        "field",
                        "read",
                        "write",
                        "schema",
                        "request_schema",
                        "request_field",
                        "read_schema",
                        "get",
                        "set",
                        "load",
                        "store",
                        "fetch_add",
                    ]
                    .map(|label| ("app.data", label)),
                );
            }
            actual.sort_unstable();
            expected_members.sort_unstable();
            assert_eq!(actual, expected_members);
            let mut compiled: Vec<_> = Op::MEMBERS
                .iter()
                .filter_map(|&(namespace, label, op)| {
                    let (expected_ns, expected_label, _) = expected(op);
                    assert_eq!(
                        (namespace, label),
                        (expected_ns, expected_label)
                    );
                    let compiled = match op {
                        Op::Time(_) => time,
                        Op::Work(_) => cfg!(feature = "native-io"),
                        Op::Data(_) => cfg!(feature = "data"),
                        Op::Io(_) => false,
                    };
                    compiled.then_some((namespace, label))
                })
                .collect();
            compiled.sort_unstable();
            assert_eq!(compiled, actual);
        }
    }

    #[test]
    fn every_registered_operation_has_an_entry_and_withholding_removes_it() {
        let mut full = context(true);
        for &(namespace, label, op) in Op::MEMBERS {
            let compiled = match op {
                Op::Time(_) => true,
                Op::Work(_) => cfg!(feature = "native-io"),
                Op::Data(_) => cfg!(feature = "data"),
                Op::Io(_) => false,
            };
            if !compiled {
                continue;
            }
            let (_, _, source) = expected(op);
            let checked = full.prepare(source).unwrap();
            let mut machine = Machine::new(full.profile.clone(), Some(100_000));
            assert!(
                matches!(
                    machine.run(&checked.code, RunLimits::default()),
                    Ok(Outcome::Request(_))
                ),
                "{namespace}.{label}"
            );
            let labels = [label];
            let selection = Selection {
                time: Some(TimeGroups {
                    monotonic: !matches!(
                        op,
                        Op::Time(TimeOp::MonotonicNow | TimeOp::Elapsed)
                    ),
                    wall: !matches!(op, Op::Time(TimeOp::WallNow)),
                    timer: !matches!(op, Op::Time(TimeOp::Sleep)),
                }),
                io: None,
                work: cfg!(feature = "native-io").then_some(Withheld(&labels)),
                data: cfg!(feature = "data").then_some(Withheld(&labels)),
            };
            let withheld = profile(&full.declarations, &selection);
            let mut machine = Machine::new(withheld, Some(100_000));
            assert!(
                matches!(
                    machine.run(&checked.code, RunLimits::default()),
                    Err(RunError::MissingMember { .. })
                ),
                "{namespace}.{label}"
            );
        }
    }

    #[test]
    fn every_entry_dispatches_its_own_operation() {
        use fipe::embed::{Reply, Request};
        use fipe::value::{resource::ResourceDomain, Value};
        let mut context = context(true);
        let domain = ResourceDomain::new();
        for &(_, _, op) in Op::MEMBERS {
            let compiled = match op {
                Op::Time(_) => true,
                Op::Work(_) => cfg!(feature = "native-io"),
                Op::Data(_) => cfg!(feature = "data"),
                Op::Io(_) => false,
            };
            if !compiled {
                continue;
            }
            let checked = context.prepare(expected(op).2).unwrap();
            let mut machine =
                Machine::new(context.profile.clone(), Some(100_000));
            let limits = RunLimits::default();
            let mut outcome = machine.run(&checked.code, limits).unwrap();
            let mut seen = vec![];
            while let Outcome::Request(Request::Call { declaration, .. }) =
                outcome
            {
                let member = {
                    let view = machine.view().unwrap();
                    let tables = view.tables();
                    let declaration = &tables.declarations[declaration];
                    (
                        tables.namespaces[declaration.namespace].clone(),
                        declaration.label.clone(),
                    )
                };
                let (id, call) =
                    machine.dispatch(&mut (), limits).unwrap().into_parts();
                let (namespace, label, _) = expected(call.op);
                assert_eq!(
                    (member.0.as_str(), member.1.as_str()),
                    (namespace, label)
                );
                seen.push(call.op);
                let value = if call.op == Op::Time(TimeOp::Elapsed) {
                    Value::Int(0)
                } else {
                    call.witness.as_ref().map_or_else(
                        || match call.op {
                            Op::Work(WorkOp::Wait) => Value::text(""),
                            Op::Time(TimeOp::Sleep)
                            | Op::Data(
                                DataOp::Write | DataOp::Set | DataOp::Store,
                            ) => Value::Unit,
                            _ => Value::Int(0),
                        },
                        |witness| domain.issue(witness, Rc::from([0u8; 8])),
                    )
                };
                let value = match &call.time_reply {
                    Some(schema) => schema.encode(Ok(value)).unwrap(),
                    None => value,
                };
                outcome = machine
                    .reply(&id, Reply::Value(Ok(value)), limits)
                    .unwrap();
            }
            assert!(matches!(outcome, Outcome::Done(Ok(_))));
            assert!(seen.contains(&op), "{op:?}");
        }
    }

    #[test]
    fn known_source_is_not_requested_again_after_the_constructor_supplies_it() {
        let mut context = Context::new(
            &Selection {
                time: Some(TimeGroups::default()),
                ..Selection::default()
            },
            fipe::library::time::SOURCES,
            "use std.time",
        )
        .unwrap();
        assert!(matches!(
            context.session.line("use std.time\ntime.duration 1"),
            Outcome::Done(Ok(_))
        ));
    }
}
