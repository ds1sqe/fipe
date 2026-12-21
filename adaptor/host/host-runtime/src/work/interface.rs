//! Checked declarations and handlers for the selected facets.
#[cfg(feature = "native-io")]
use super::routing::native_io;
use super::time::TimeReply;
use super::{DataOp, Rc, Refusal, Span, TimeGroups, Value};
use fipe_admit::admit::CheckedMachine;
use fipe_base::meter::{
    declarations::Limits as DeclarationLimits, OfferLimits,
};
use fipe_host_contract::declarations;
use fipe_host_contract::{
    offers::{Offer, Offers, Transport},
    CheckedDeclarations,
};
use fipe_semantic::decl::{self, Declarations};
use fipe_semantic::resolve;
use fipe_value::value::resource::{ResourceStep, ResourceType};

/// Canonical facets installed in a context. `None` omits a facet entirely.
///
/// Declarations are registered in the order `time_types`, `time_effects`,
/// `io_types`, `io_effects`, `app.work`, `app.data`, skipping unselected
/// facets. A selected facet installs all its declarations. The host offers
/// only the selected members it implements. Admission refuses a run that
/// can reach any other member before the first host call. Io and work
/// require `native-io`, data requires `data`. Selecting an uncompiled facet
/// is a construction error in every build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection<'a> {
    /// `Some(TimeGroups::default())` declares time members without offering them.
    pub time: Option<TimeGroups>,
    /// `Some(IoGroups::default())` declares io members without offering them.
    pub io: Option<IoGroups>,
    /// Legacy work members to omit; `Some(Withheld(&[]))` enters all of them.
    pub work: Option<Withheld<'a>>,
    /// Legacy data members to omit; `Some(Withheld(&[]))` enters all of them.
    pub data: Option<Withheld<'a>>,
}
/// Io effect groups, independent of declaration installation.
///
/// The host offers no io member yet. A reachable io call causes refusal
/// before any host call or accounting, regardless of the selected groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoGroups {
    /// `read`, `write`, `flush`, `write_all`, `read_exact` and `budget`.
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
pub(super) enum TimeOp {
    MonotonicNow,
    Elapsed,
    WallNow,
    Sleep,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Time(TimeOp),
    Work(WorkOp),
    Data(DataOp),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Inline,
    Attempt,
    Delivery,
}
impl Op {
    // One closed table supplies offers and classifies pending requests.
    // `io_effects` has no rows yet, so a reachable io member refuses before
    // calls or accounting.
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
            Self::Work(WorkOp::File | WorkOp::Stream | WorkOp::View) => {
                Class::Inline
            }
        }
    }
}
/// The private call description each `app.work` or `app.data` handler returns.
/// The execution's router applies it to the Host and answers with a result
/// or a wait.
pub(super) struct Call {
    pub(super) op: Op,
    pub(super) time_reply: Option<TimeReply>,
    pub(super) arguments: Vec<Value>,
    /// The resource type the handler reads from `HostCall` for the pending result.
    pub(super) witness: Option<ResourceType>,
    pub(super) namespace_index: usize,
    pub(super) span: Span,
}
pub(super) type Machine = CheckedMachine<'static, (), Call>;
pub(super) type WorkOffers = Offers<'static, (), Call>;

pub(super) fn declarations(selection: &Selection<'_>) -> Declarations {
    let mut declarations = Declarations::new();
    let mut load = |namespace: &str, text: &str| {
        declarations
            .module(namespace, text)
            .unwrap_or_else(|errors| {
                panic!("{}", decl::diagnostics(namespace, text, &errors))
            });
    };
    if selection.time.is_some() {
        for &(namespace, text) in declarations::time::DECLARATIONS {
            load(namespace, text);
        }
    }
    if selection.io.is_some() {
        for &(namespace, text) in declarations::io::DECLARATIONS {
            load(namespace, text);
        }
    }
    #[cfg(feature = "native-io")]
    if selection.work.is_some() {
        load("app.work", native_io::API);
    }
    #[cfg(feature = "data")]
    if selection.data.is_some() {
        load("app.data", crate::data::API);
    }
    declarations
}
/// The same operation table builds the offers and classifies each pass.
/// Core refuses reachable members without an offer before dispatch.
pub(super) fn offers(
    declarations: &Declarations,
    selection: &Selection<'_>,
) -> Rc<WorkOffers> {
    let checked_declarations = CheckedDeclarations::check(
        declarations,
        &[],
        DeclarationLimits::default(),
    )
    .unwrap();
    let offer_rows = checked_declarations
        .members()
        .iter()
        .enumerate()
        .filter_map(|(selector, source)| {
            let resolve::Origin::Host(namespace) = &source.member.origin else {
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
            };
            if !selected {
                return None;
            }
            Some(Offer::new(
                checked_declarations.declaration(selector)?,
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
                        arguments: call.arguments().to_vec(),
                        witness: match op {
                            Op::Time(TimeOp::MonotonicNow) => call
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
                            _ => call.pending_resource_type().ok(),
                        },
                        namespace_index: call.namespace(),
                        span: call.site(),
                    }
                },
            ))
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

#[cfg(test)]
#[path = "interface_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "interface_registry_tests.rs"]
mod registry_tests;
