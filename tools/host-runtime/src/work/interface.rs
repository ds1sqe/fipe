//! Checked declarations and handlers for the selected facets.
#[cfg(feature = "native-io")]
use super::native_io;
use super::{CheckedMachine, InterfaceLimits, Profile, ProfileLimits, Rc};
#[cfg(any(feature = "native-io", feature = "data"))]
use super::{Span, Value};
use fipe::admission::{Entry as Handler, Transport};
#[cfg(any(feature = "native-io", feature = "data"))]
use fipe::value::resource::ResourceType;
use fipe::{admission::Interface, decl::Declarations};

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
pub(super) enum Op {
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
    // The same closed table creates entries and classifies pending requests.
    const MEMBERS: &'static [(&'static str, &'static str, Self)] = &[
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
            Self::Work(
                WorkOp::StartRead
                | WorkOp::StartStreamRead
                | WorkOp::StartReadInto,
            ) => Class::Attempt,
            Self::Work(WorkOp::Wait) | Self::Data(_) => Class::Delivery,
            Self::Work(WorkOp::File | WorkOp::Stream | WorkOp::View) => {
                Class::Inline
            }
        }
    }
}
/// The private call description every `app.work`/`app.data` entry returns.
/// The execution's router applies it to the Host and answers with a result
/// or a wait.
pub(super) struct Call {
    pub(super) op: Op,
    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) arguments: Vec<Value>,
    /// The pending result's resource type, read through the `Invocation`.
    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) witness: Option<ResourceType>,
    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) namespace_index: usize,
    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) span: Span,
}
pub(super) type Machine = CheckedMachine<'static, (), Call>;
pub(super) type WorkProfile = Profile<'static, (), Call>;

pub(super) fn declarations() -> Declarations {
    let declarations = Declarations::new();
    #[cfg(any(feature = "native-io", feature = "data"))]
    let mut declarations = declarations;
    #[cfg(feature = "native-io")]
    declarations.module("app.work", native_io::API).unwrap();
    #[cfg(feature = "data")]
    declarations.module("app.data", crate::data::API).unwrap();
    declarations
}
/// One entry per member except `withheld`. The interface and the entries
/// come from the same declarations here; `Profile::new` refuses an entry
/// built for another interface's member.
pub(super) fn profile(withheld: &[&str]) -> Rc<WorkProfile> {
    let interface =
        Interface::check(&declarations(), &[], InterfaceLimits::default())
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
            if !source.member.provider || withheld.contains(&label) {
                return None;
            }
            let op = Op::lookup(namespace.as_str(), label)?;
            Some(Handler::new(
                interface.provider(selector)?,
                Transport::Value,
                move |(), #[allow(unused_mut, unused_variables)] mut call| {
                    Call {
                        op,
                        #[cfg(any(feature = "native-io", feature = "data"))]
                        arguments: call.arguments().to_vec(),
                        #[cfg(any(feature = "native-io", feature = "data"))]
                        witness: call.pending_resource_type().ok(),
                        #[cfg(any(feature = "native-io", feature = "data"))]
                        namespace_index: call.namespace(),
                        #[cfg(any(feature = "native-io", feature = "data"))]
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
