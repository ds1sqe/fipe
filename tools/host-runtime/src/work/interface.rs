//! Checked declarations and handlers for the selected facets.
#[cfg(feature = "native-io")]
use super::native_io;
use super::{CheckedMachine, InterfaceLimits, Profile, ProfileLimits, Rc};
#[cfg(any(feature = "native-io", feature = "data"))]
use super::{Span, Value};
#[cfg(any(feature = "native-io", feature = "data"))]
use fipe::admission::{Entry as Handler, Transport};
#[cfg(any(feature = "native-io", feature = "data"))]
use fipe::value::resource::ResourceType;
use fipe::{admission::Interface, decl::Declarations};
/// The private call description every `app.work`/`app.data` entry returns.
/// The execution's router applies it to the Host and answers with a result
/// or a wait.
#[cfg(any(feature = "native-io", feature = "data"))]
pub(super) struct Call {
    pub(super) namespace: Rc<str>,
    pub(super) label: Rc<str>,
    pub(super) arguments: Vec<Value>,
    /// The pending result's resource type, read through the `Invocation`.
    pub(super) witness: Option<ResourceType>,
    pub(super) namespace_index: usize,
    pub(super) span: Span,
}
#[cfg(not(any(feature = "native-io", feature = "data")))]
pub(super) type Call = ();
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
    #[cfg(any(feature = "native-io", feature = "data"))]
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
            let (namespace, label): (Rc<str>, Rc<str>) =
                (namespace.as_str().into(), label.into());
            Some(Handler::new(
                interface.provider(selector)?,
                Transport::Value,
                move |(), mut call| Call {
                    namespace: namespace.clone(),
                    label: label.clone(),
                    arguments: call.arguments().to_vec(),
                    witness: call.pending_resource_type().ok(),
                    namespace_index: call.namespace(),
                    span: call.site(),
                },
            ))
        })
        .collect();
    #[cfg(not(any(feature = "native-io", feature = "data")))]
    let entries = {
        let _ = withheld;
        vec![]
    };
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}
