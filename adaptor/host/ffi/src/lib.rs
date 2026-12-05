//! Optional native providers, independent of Standard and the OS.
//!
//! The embedding driver retains permission decisions and delivers the result
//! through `Machine::reply`, which validates it against the Fipe declaration.
//! Only trusted native code may implement the unsafe ABI contract.
//!
//! On the checked path, [`Provider::bind`] builds the admission profile's
//! entries from one exact provider, and dispatch reaches the C callback only
//! through [`Provider::call_invocation`]. This is qualified for linked static
//! code only: the descriptor and its code live in the process image for the
//! borrow. Dynamic loading and unloading are not qualified.
pub mod abi;
mod values;

use fipe_base::meter::interface;
use fipe_embed::embed::Request;
use fipe_hir::hir::{Tables, Type};
use fipe_host_contract::profile::{Entry, Invocation, Transport};
use fipe_host_contract::Interface;
use fipe_semantic::{
    decl::{self, Declarations},
    resolve::Origin,
    types,
};
use fipe_value::value::{Prelude, Value};
use std::{ffi::c_void, fmt, marker::PhantomData, rc::Rc};

/// A provider registration, conversion, or invocation failure.
#[derive(Debug)]
pub enum Error {
    Contract(&'static str),
    Declarations(Vec<decl::Error>),
    Host(String),
    /// A [`Provider::bind`] entry received a call whose declaration is not
    /// the member it was bound for: another module, another label, or other
    /// scalar tags.
    /// It is refused before the native callback runs. `Profile::new` already
    /// refuses such an entry, so this is defence in depth.
    Mismatch {
        member: String,
    },
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Contract(message) => f.write_str(message),
            Self::Declarations(errors) => {
                write!(f, "invalid provider declarations: {errors:?}")
            }
            Self::Host(message) => f.write_str(message),
            Self::Mismatch { member } => write!(
                f,
                "the call is not the member `{member}` this entry was bound for"
            ),
        }
    }
}
impl std::error::Error for Error {}

/// A profile entry bound to one provider; its handler returns the
/// provider's own result, for the caller to turn into a `Reply`.
pub type Binding<'p, H> = Entry<'p, H, Result<Value, Error>>;

/// A borrowed, synchronous provider. It is intentionally neither Send nor Sync.
/// Resource ownership and concurrent execution await their upstream contracts.
pub struct Provider<'a> {
    descriptor: &'a abi::Provider,
    module: String,
    source: String,
    _local: PhantomData<Rc<()>>,
}
impl<'a> Provider<'a> {
    /// Validate a descriptor without invoking provider code.
    ///
    /// # Safety
    /// The descriptor and its buffers must be immutable and valid for `'a`.
    /// Nonempty nonnull buffers admitted by metadata checks must designate
    /// initialized storage in one live allocation. `call` must validate function
    /// labels, argument counts and tags before using inputs. It emits once,
    /// synchronously on the invoking thread, without overlapping/reentrant emit,
    /// retaining inputs/context/emitter, or unwinding across either callback.
    /// Every emitted Value field, including inactive fields, is initialized;
    /// padding need not be. Only selected text needs live backing storage.
    /// Emitted storage stays valid/aligned until emit returns. Shared mutable
    /// state must be safely reentrant or externally serialized across ALL
    /// wrappers; this wrapper's !Send/!Sync marker is insufficient for that.
    /// Code remains loaded for `'a`. Foreign code is trusted; metadata checks
    /// cannot establish pointer provenance or allocation liveness.
    ///
    /// # Errors
    /// Unsupported version/size, missing callback, invalid UTF-8/declarations.
    pub unsafe fn new(descriptor: &'a abi::Provider) -> Result<Self, Error> {
        if descriptor.version != abi::VERSION
            || descriptor.size != size_of::<abi::Provider>()
        {
            return Err(Error::Contract(
                "unsupported provider ABI version or size",
            ));
        }
        if descriptor.call.is_none() {
            return Err(Error::Contract("provider has no call function"));
        }
        let module = unsafe { values::text(descriptor.module)? }.to_owned();
        let source =
            unsafe { values::text(descriptor.declarations)? }.to_owned();
        Declarations::new()
            .module(&module, &source)
            .map_err(Error::Declarations)?;
        Ok(Self {
            descriptor,
            module,
            source,
            _local: PhantomData,
        })
    }

    /// Register the checked API without replacing another host's module.
    ///
    /// # Errors
    /// An existing module or declarations incompatible with this host.
    pub fn register(
        &self,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        if declarations.get_module(&self.module).is_some() {
            return Err(Error::Contract(
                "provider module is already registered",
            ));
        }
        declarations
            .module(&self.module, &self.source)
            .map_err(Error::Declarations)
    }

    #[must_use]
    pub fn module(&self) -> &str {
        &self.module
    }
    #[must_use]
    pub fn declarations(&self) -> &str {
        &self.source
    }

    /// Invoke after the driver has authorized the call and its environment.
    /// A returned value must still pass through the embedding reply validator.
    ///
    /// # Errors
    /// A different module, unsupported values, malformed reply, or host Fault.
    pub fn call(
        &mut self,
        request: &Request,
        tables: &Tables,
    ) -> Result<Value, Error> {
        let Request::Call {
            declaration,
            arguments,
            ..
        } = request
        else {
            return Err(Error::Contract(
                "a provider answers calls, not file requests",
            ));
        };
        self.invoke(*declaration, arguments, tables)
    }

    /// Invoke a call that a `CheckedMachine` dispatched to an entry from
    /// [`bind`](Self::bind). It reads only the immutable descriptor, so it
    /// takes `&self`, which lets a profile entry borrow this exact provider.
    /// It performs the same checks and conversions as [`call`](Self::call).
    ///
    /// # Errors
    /// A different module, unsupported values, malformed reply, or host Fault.
    pub fn call_invocation(
        &self,
        invocation: &Invocation<'_>,
    ) -> Result<Value, Error> {
        self.invoke(
            invocation.declaration(),
            invocation.arguments(),
            invocation.tables(),
        )
    }

    /// Bind each named member of this provider's module to an admission
    /// [`Entry`] of `interface`. Each entry's handler borrows this exact
    /// provider, so a run admitted against it is served by this descriptor;
    /// the `H` passed to `CheckedMachine::dispatch` is ignored, so another
    /// provider of the same Rust type cannot serve it. Each entry records
    /// its member's full declared contract, refinements included, so
    /// `Profile::new` refuses it before any run unless the profile's
    /// interface has the same member and contract at its selector: a
    /// reordered interface, another module, arity, scalar type tag or only a
    /// range (`U8` instead of `Integer`) is refused before any callback.
    /// Each entry also keeps the label, module and scalar tags of its member
    /// and refuses any other call with [`Error::Mismatch`] before the
    /// callback runs; `Profile::new` makes that guard unreachable, and it
    /// stays as defence in depth. Admission refuses a run that reaches a
    /// member left out with `MissingMember` before any callback.
    ///
    /// Static linking only: the descriptor's code must stay loaded for `'p`.
    /// Dynamic unloading is not qualified.
    ///
    /// # Errors
    /// A name that is not a provider member of this module in `interface`,
    /// a name given twice, a member whose contract differs from this
    /// provider's declarations, or a parameter or result type outside the
    /// scalar ABI. Nothing is bound and no callback runs on error.
    pub fn bind<'p, H: 'p>(
        &'p self,
        interface: &Interface,
        members: &[&str],
    ) -> Result<Vec<Binding<'p, H>>, Error> {
        let mut own = Declarations::new();
        self.register(&mut own)?;
        let own = Interface::check(&own, &[], interface::Limits::default())
            .map_err(|_| {
                Error::Contract("provider declarations do not check")
            })?;
        if members
            .iter()
            .enumerate()
            .any(|(index, name)| members[..index].contains(name))
        {
            return Err(Error::Contract("selected member is named twice"));
        }
        let origin = Origin::Host(self.module.clone());
        members
            .iter()
            .map(|name| {
                let mut found = interface
                    .members()
                    .iter()
                    .enumerate()
                    .filter(|(_, source)| {
                        let member = &source.member;
                        member.provider
                            && member.owner.is_none()
                            && member.origin == origin
                            && member.name == *name
                    })
                    .map(|(selector, _)| selector);
                let (Some(provider), None) = (
                    found.next().and_then(|selector| interface.provider(selector)),
                    found.next(),
                ) else {
                    return Err(Error::Contract(
                        "selected member is not one provider member",
                    ));
                };
                let selector = provider.selector();
                own.compatible(
                    interface,
                    &[selector],
                    interface::Limits::default(),
                )
                .map_err(|_| {
                    Error::Contract(
                        "selected member differs from the provider declarations",
                    )
                })?;
                let tags =
                    scalar_scheme(&interface.members()[selector].scheme)?;
                let member = (*name).to_owned();
                Ok(Entry::new(provider, Transport::Scalar, move |_: &mut H, call| {
                    // Any declaration `signature` refuses (another module,
                    // a type outside the scalar ABI) is not the bound member.
                    let bound = self
                        .signature(call.declaration(), call.tables())
                        .is_ok_and(|(label, called)| {
                            label == member && called == tags
                        });
                    if !bound {
                        return Err(Error::Mismatch {
                            member: member.clone(),
                        });
                    }
                    self.call_invocation(&call)
                }))
            })
            .collect()
    }

    /// The label and the scalar tags (parameters, then the result) of a
    /// declaration of this provider's module.
    fn signature<'t>(
        &self,
        declaration: usize,
        tables: &'t Tables,
    ) -> Result<(&'t str, Vec<u32>), Error> {
        let declared = tables
            .declarations
            .get(declaration)
            .ok_or(Error::Contract("unknown host declaration"))?;
        if tables.namespaces.get(declared.namespace) != Some(&self.module) {
            return Err(Error::Contract(
                "call belongs to a different provider",
            ));
        }
        let prelude = Prelude::new(tables);
        let mut ty = &declared.ty;
        let mut tags = Vec::new();
        while let Type::Function { parameter, result } = ty {
            tags.push(values::tag(parameter, &prelude)?);
            ty = result;
        }
        // Opaque results must be refused before even a scalar-only callback runs.
        tags.push(values::tag(ty, &prelude)?);
        Ok((&declared.label, tags))
    }

    fn invoke(
        &self,
        declaration: usize,
        arguments: &[Value],
        tables: &Tables,
    ) -> Result<Value, Error> {
        let (label, mut tags) = self.signature(declaration, tables)?;
        tags.pop();
        if tags.len() != arguments.len() {
            return Err(Error::Contract("wrong native argument count"));
        }
        let arguments = arguments
            .iter()
            .zip(tags)
            .map(|(value, tag)| values::encode(value, tag))
            .collect::<Result<Vec<_>, _>>()?;
        let mut reply = Reply {
            value: None,
            duplicate: false,
        };
        // Registration establishes callback validity; all borrowed storage lives through emit.
        let status = unsafe {
            self.descriptor
                .call
                .ok_or(Error::Contract("provider has no call function"))?(
                abi::Bytes::new(label.as_bytes()),
                arguments.as_ptr(),
                arguments.len(),
                emit,
                (&raw mut reply).cast(),
            )
        };
        if reply.duplicate {
            return Err(Error::Contract(
                "provider emitted more than one reply",
            ));
        }
        let value = reply
            .value
            .ok_or(Error::Contract("provider emitted no reply"))??;
        match (status, value) {
            (0, value) => Ok(value),
            (1, Value::Text(message)) => Err(Error::Host((*message).clone())),
            (1, _) => Err(Error::Contract("a host Fault must be UTF-8 text")),
            _ => Err(Error::Contract("unknown provider call status")),
        }
    }
}

/// Refuse at bind time what `invoke` would refuse at call time: a generic
/// member or a type outside `()`, `Integer`, `F64` and `String`. A refinement
/// such as `I64` is carried by its meaning, as it is after lowering.
/// Returns the tags `signature` gives the lowered declaration.
fn scalar_scheme(scheme: &types::Scheme) -> Result<Vec<u32>, Error> {
    const fn unsupported() -> Error {
        Error::Contract("unsupported native declaration type")
    }
    fn tag(ty: &types::Type) -> Result<u32, Error> {
        match ty {
            types::Type::Unit => Ok(abi::UNIT),
            types::Type::Limited { meaning, .. } => tag(meaning),
            types::Type::Named { name, arguments }
                if arguments.is_empty() && name.origin == Origin::Prelude =>
            {
                match name.name.as_str() {
                    "Integer" => Ok(abi::INTEGER),
                    "F64" => Ok(abi::FLOAT),
                    "String" => Ok(abi::TEXT),
                    _ => Err(unsupported()),
                }
            }
            _ => Err(unsupported()),
        }
    }
    if !scheme.variables.is_empty() {
        return Err(unsupported());
    }
    let mut ty = &scheme.ty;
    let mut tags = Vec::new();
    while let types::Type::Function { parameter, result } = ty {
        tags.push(tag(parameter)?);
        ty = result;
    }
    tags.push(tag(ty)?);
    Ok(tags)
}

struct Reply {
    value: Option<Result<Value, Error>>,
    duplicate: bool,
}

unsafe extern "C" fn emit(
    context: *mut c_void,
    value: *const abi::Value,
) -> u32 {
    // The context is created by call and is never exposed beyond its duration.
    let reply = unsafe { &mut *context.cast::<Reply>() };
    if reply.value.is_some() {
        reply.duplicate = true;
        return 1;
    }
    let result = unsafe { values::slice(value, 1) }
        .and_then(|values| unsafe { values::decode(&values[0]) });
    let status = u32::from(result.is_err());
    reply.value = Some(result);
    status
}
