//! Optional native providers, independent of Standard and the OS.
//!
//! The embedding driver retains permission decisions and delivers the result
//! through `Machine::reply`, which validates it against the Fipe declaration.
//! Only trusted native code may implement the unsafe ABI contract.
//!
//! On the checked path, each handler built by [`Provider::bind`] borrows
//! the provider and calls [`Provider::handle`] to reach its C callback.
//! Only static linking is qualified. The descriptor and its code must stay
//! in the process image for the duration of the borrow. Dynamic loading and
//! unloading are outside that guarantee.
#![deny(clippy::wildcard_enum_match_arm)]

pub mod abi;
mod values;

use fipe_base::error::{nat, Entry, Kind};
use fipe_base::meter::declarations;
use fipe_embed::embed::Request;
use fipe_hir::hir::{Tables, Type};
use fipe_host_contract::offers::{self, HostCall, Transport};
use fipe_host_contract::CheckedDeclarations;
use fipe_semantic::{
    decl::{self, Declarations},
    resolve::Origin,
    types,
};
use fipe_value::value::{Prelude, Value};
use std::{ffi::c_void, fmt, marker::PhantomData, rc::Rc};

/// An error registering a provider, converting a value or handling a call.
///
/// Use [`Self::diagnostic`] to report the reason to a Rust caller. When
/// answering a program, [`Display`](fmt::Display) keeps the original text.
///
/// ```
/// use fipe_ffi::Error;
/// let error = Error::Host("no reply today\ntry again".into());
/// assert_eq!(error.to_string(), "no reply today\ntry again");
/// assert_eq!(error.diagnostic(),
///     r"error[NAT051] native.provider-fault: no reply today\ntry again");
/// ```
///
/// Registration distinguishes a descriptor's version, size and callback.
/// Binding can return the original declaration check or comparison.
///
/// ```
/// use fipe_base::meter::declarations;
/// use fipe_ffi::Error;
/// let missing = declarations::Error::MissingMember { required: 4 };
/// let invalid = declarations::Error::InvalidContract {
///     module: 0, site: Default::default(),
/// };
/// for (error, id) in [
///     (Error::Version(1), "NAT038"),
///     (Error::DescriptorSize(0), "NAT039"),
///     (Error::MissingCall, "NAT040"),
///     (Error::RegisteredModule("demo".into()), "NAT041"),
///     (Error::Check(invalid), "ADM028"),
///     (Error::RepeatedMember("echo".into()), "NAT043"),
///     (Error::MemberSelection {
///         module: "demo".into(), member: "read".into(),
///     }, "NAT044"),
///     (Error::Compatibility(missing), "ADM029"),
///     (Error::DeclarationType, "NAT054"),
///     (Error::GenericMember, "NAT055"),
/// ] {
///     assert_eq!(error.entry().unwrap().id, id);
/// }
/// ```
///
/// A caller can distinguish a wrong argument type from a nonfinite F64
/// and an unfamiliar reply tag from a nonfinite reply.
///
/// ```
/// use fipe_ffi::Error;
/// for (error, id) in [
///     (Error::FileRequest("math".into()), "NAT042"),
///     (Error::DeclarationIndex(10), "NAT045"),
///     (Error::NamespaceIndex(5), "NAT046"),
///     (Error::ProviderModule {
///         expected: "demo".into(), actual: "store".into(),
///     }, "NAT047"),
///     (Error::ArgumentCount { expected: 2, actual: 1 }, "NAT048"),
///     (Error::RepeatedReply, "NAT049"),
///     (Error::MissingReply, "NAT050"),
///     (Error::FaultType, "NAT052"),
///     (Error::CallStatus(8), "NAT053"),
///     (Error::NullBuffer, "NAT056"),
///     (Error::BufferAlignment, "NAT057"),
///     (Error::BufferLength, "NAT058"),
///     (Error::TextEncoding { valid_up_to: 2 }, "NAT059"),
///     (Error::IntegerForm, "NAT060"),
///     (Error::ArgumentFloat, "NAT061"),
///     (Error::ArgumentType {
///         expected: "Integer", actual: "String",
///     }, "NAT062"),
///     (Error::ReplyFloat, "NAT063"),
///     (Error::ReplyTag(8), "NAT064"),
/// ] {
///     assert_eq!(error.entry().unwrap().id, id);
/// }
/// ```
#[derive(Debug)]
pub enum Error {
    /// The ABI version supplied by the provider.
    Version(u32),
    /// The descriptor size in bytes supplied by the provider.
    DescriptorSize(usize),
    MissingCall,
    /// The provider source and the errors in it.
    ///
    /// ```
    /// use fipe_ffi::Error;
    /// use fipe_semantic::decl::Declarations;
    /// let source = "x = 1\nx = 2";
    /// let errors = Declarations::new().module("demo", source).unwrap_err();
    /// let error = Error::Declarations {
    ///     module: "demo".into(), source: source.into(), errors,
    /// };
    /// assert_eq!(error.to_string(), "invalid provider declarations: demo:2:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1");
    /// ```
    Declarations {
        module: String,
        source: String,
        errors: Vec<decl::Error>,
    },
    RegisteredModule(String),
    FileRequest(String),
    /// Checking the provider's own declarations during binding.
    Check(declarations::Error),
    RepeatedMember(String),
    MemberSelection {
        module: String,
        member: String,
    },
    /// Comparing a selected declaration with the provider's own.
    Compatibility(declarations::Error),
    /// A handler built by [`Provider::bind`] received a call with a
    /// different module, label or scalar tags. The handler refuses it
    /// before invoking the native callback. This guards against a
    /// mismatch that `Offers::new` already checks at construction.
    Mismatch {
        member: String,
    },
    DeclarationIndex(usize),
    NamespaceIndex(usize),
    ProviderModule {
        expected: String,
        actual: String,
    },
    ArgumentCount {
        expected: usize,
        actual: usize,
    },
    RepeatedReply,
    MissingReply,
    /// The original message returned with status 1.
    Host(String),
    FaultType,
    CallStatus(u32),
    DeclarationType,
    GenericMember,
    NullBuffer,
    BufferAlignment,
    BufferLength,
    TextEncoding {
        valid_up_to: usize,
    },
    /// An Integer argument in the `Value::Big` representation.
    IntegerForm,
    /// A nonfinite argument for an F64 parameter.
    ArgumentFloat,
    ArgumentType {
        expected: &'static str,
        actual: &'static str,
    },
    /// A FLOAT reply containing a nonfinite value.
    ReplyFloat,
    /// A tag outside the scalar ABI.
    ReplyTag(u32),
}

impl Error {
    /// The entry for the first cause, or none for an empty declaration list.
    ///
    /// ```
    /// use fipe_ffi::Error;
    /// assert_eq!(Error::Version(1).entry().unwrap().id, "NAT038");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> Option<&'static Entry> {
        Some(match self {
            Self::Version(_) => &nat::ABI_VERSION,
            Self::DescriptorSize(_) => &nat::DESCRIPTOR_SIZE,
            Self::MissingCall => &nat::CALL_FUNCTION,
            Self::Declarations { errors, .. } => {
                match errors.as_slice().first() {
                    Some(error) => error.reason.entry(),
                    None => return None,
                }
            }
            Self::RegisteredModule(_) => &nat::REGISTERED_MODULE,
            Self::FileRequest(_) => &nat::FILE_REQUEST,
            Self::Check(error) | Self::Compatibility(error) => error.entry(),
            Self::RepeatedMember(_) => &nat::REPEATED_MEMBER,
            Self::MemberSelection { .. } => &nat::PROVIDER_MEMBER,
            Self::Mismatch { .. } => &nat::DEFECT,
            Self::DeclarationIndex(_) => &nat::DECLARATION_INDEX,
            Self::NamespaceIndex(_) => &nat::NAMESPACE_INDEX,
            Self::ProviderModule { .. } => &nat::PROVIDER_MODULE,
            Self::ArgumentCount { .. } => &nat::ARGUMENT_COUNT,
            Self::RepeatedReply => &nat::REPEATED_REPLY,
            Self::MissingReply => &nat::MISSING_REPLY,
            Self::Host(_) => &nat::PROVIDER_FAULT,
            Self::FaultType => &nat::FAULT_TYPE,
            Self::CallStatus(_) => &nat::CALL_STATUS,
            Self::DeclarationType => &nat::DECLARATION_TYPE,
            Self::GenericMember => &nat::GENERIC_MEMBER,
            Self::NullBuffer => &nat::NULL_BUFFER,
            Self::BufferAlignment => &nat::BUFFER_ALIGNMENT,
            Self::BufferLength => &nat::BUFFER_LENGTH,
            Self::TextEncoding { .. } => &nat::PROVIDER_UTF8,
            Self::IntegerForm => &nat::INTEGER_FORM,
            Self::ArgumentFloat => &nat::ARGUMENT_FLOAT,
            Self::ArgumentType { .. } => &nat::ARGUMENT_TYPE,
            Self::ReplyFloat => &nat::REPLY_FLOAT,
            Self::ReplyTag(_) => &nat::REPLY_TAG,
        })
    }

    /// The kind of the first cause, if any.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_ffi::Error;
    /// assert_eq!(Error::Host("closed".into()).kind(), Some(Kind::Fault));
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Option<Kind> {
        match self.entry() {
            Some(entry) => Some(entry.kind),
            None => None,
        }
    }

    /// One labelled line per cause. Keep this separate from the message
    /// sent back to a program in a reply.
    ///
    /// ```
    /// use fipe_ffi::Error;
    /// let error = Error::ArgumentCount { expected: 2, actual: 1 };
    /// assert_eq!(error.diagnostic(),
    ///     "error[NAT048] native.argument-count: argument count is 1, expected 2");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> String {
        use nat::visible;
        let detail = match self {
            Self::Version(n) => format!(
                "expected provider ABI version {}, received {n}",
                abi::VERSION
            ),
            Self::DescriptorSize(n) => format!(
                "expected a provider descriptor of {} bytes, received {n}",
                size_of::<abi::Provider>()
            ),
            Self::MissingCall
            | Self::RepeatedReply
            | Self::MissingReply
            | Self::DeclarationType => self.to_string(),
            Self::Declarations { module, errors, .. } => {
                if !errors.is_empty() {
                    return self.to_string();
                }
                format!("no declaration diagnostics for `{}`", visible(module))
            }
            Self::RegisteredModule(module) => format!(
                "provider module `{}` is already registered",
                visible(module)
            ),
            Self::FileRequest(stem) => format!(
                "a provider cannot answer the file request for `{}`",
                visible(stem)
            ),
            Self::Check(error) | Self::Compatibility(error) => {
                return error.diagnostic().to_string()
            }
            Self::RepeatedMember(member) => {
                format!("selected member `{}` is named twice", visible(member))
            }
            Self::MemberSelection { module, member } => format!(
                "`{}` does not select exactly one external member of `{}`",
                visible(member),
                visible(module)
            ),
            Self::Mismatch { member } => format!(
                "the call does not match the bound member `{}`",
                visible(member)
            ),
            Self::DeclarationIndex(index) => {
                format!("there is no host declaration at index {index}")
            }
            Self::NamespaceIndex(index) => {
                format!("there is no namespace at index {index}")
            }
            Self::ProviderModule { expected, actual } => format!(
                "the call names module `{}` but this provider serves `{}`",
                visible(actual),
                visible(expected)
            ),
            Self::ArgumentCount { expected, actual } => {
                format!("argument count is {actual}, expected {expected}")
            }
            Self::Host(message) => visible(message).to_string(),
            Self::FaultType => "provider status 1 requires a TEXT reply".into(),
            Self::CallStatus(status) => {
                format!("expected provider status 0 or 1, received {status}")
            }
            Self::GenericMember => {
                "a generic member cannot use the scalar ABI".into()
            }
            Self::NullBuffer => {
                "a nonempty native buffer has a null pointer".into()
            }
            Self::BufferAlignment => {
                "the native buffer is not aligned for its elements".into()
            }
            Self::BufferLength => {
                "the native buffer size exceeds isize::MAX bytes".into()
            }
            Self::TextEncoding { valid_up_to } => {
                format!("native text is not UTF-8 at byte {valid_up_to}")
            }
            Self::IntegerForm => {
                "the native Integer argument uses Value::Big, which the \
                 scalar ABI cannot carry"
                    .into()
            }
            Self::ArgumentFloat => "the F64 argument is not finite".into(),
            Self::ArgumentType { expected, actual } => format!(
                "expected an argument of type {}, received {}",
                visible(expected),
                visible(actual)
            ),
            Self::ReplyFloat => {
                "the provider's FLOAT reply is not finite".into()
            }
            Self::ReplyTag(tag) => format!("unknown provider reply tag {tag}"),
        };
        match self.entry() {
            Some(entry) => format!("{}: {detail}", entry.label()),
            None => detail,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Handlers use this exact text in Reply::Value.
        let message = match self {
            Self::Version(_) | Self::DescriptorSize(_) => {
                "unsupported provider ABI version or size"
            }
            Self::MissingCall => "provider has no call function",
            Self::Declarations {
                module,
                source,
                errors,
            } => {
                return write!(
                    f,
                    "invalid provider declarations: {}",
                    decl::diagnostics(module, source, errors)
                );
            }
            Self::RegisteredModule(_) => {
                "provider module is already registered"
            }
            Self::FileRequest(_) => {
                "a provider answers calls, not file requests"
            }
            Self::Check(_) => "provider declarations do not check",
            Self::RepeatedMember(_) => "selected member is named twice",
            Self::MemberSelection { .. } => {
                "selected member is not one provider member"
            }
            Self::Compatibility(_) => {
                "selected member differs from the provider declarations"
            }
            Self::Mismatch { member } => {
                return write!(
                    f, "the call is not the member `{member}` this entry was bound for"
                );
            }
            Self::DeclarationIndex(_) => "unknown host declaration",
            Self::NamespaceIndex(_) | Self::ProviderModule { .. } => {
                "call belongs to a different provider"
            }
            Self::ArgumentCount { .. } => "wrong native argument count",
            Self::RepeatedReply => "provider emitted more than one reply",
            Self::MissingReply => "provider emitted no reply",
            Self::Host(message) => message,
            Self::FaultType => "a host Fault must be UTF-8 text",
            Self::CallStatus(_) => "unknown provider call status",
            Self::DeclarationType | Self::GenericMember => {
                "unsupported native declaration type"
            }
            Self::NullBuffer | Self::BufferAlignment | Self::BufferLength => {
                "invalid native slice"
            }
            Self::TextEncoding { .. } => "native text is not UTF-8",
            Self::IntegerForm => "native Integer argument exceeds i64 range",
            Self::ArgumentFloat | Self::ArgumentType { .. } => {
                "invalid native scalar argument"
            }
            Self::ReplyFloat | Self::ReplyTag(_) => {
                "unknown native tag or nonfinite float"
            }
        };
        f.write_str(message)
    }
}
impl std::error::Error for Error {}

/// An offer whose handler borrows a provider and returns its result.
/// The caller turns that result into a `Reply`.
pub type Offer<'p, H> = offers::Offer<'p, H, Result<Value, Error>>;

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
    /// # Example
    ///
    /// Construct a provider for `demo.ping` and check the version reported
    /// when the same descriptor names an earlier ABI.
    ///
    /// ```
    /// use fipe_ffi::{abi, Error, Provider};
    /// use std::{ffi::c_void, ptr};
    ///
    /// unsafe extern "C" fn call(
    ///     name: abi::Bytes, _: *const abi::Value, count: usize,
    ///     emit: abi::Emit, context: *mut c_void,
    /// ) -> u32 {
    ///     // The adapter lends the label. Ping takes no arguments.
    ///     let label = ptr::slice_from_raw_parts(name.data, name.len);
    ///     let (status, reply) = match (unsafe { label.as_ref() }, count) {
    ///         (Some(b"ping"), 0) => (0, abi::Value::default()),
    ///         _ => (1, abi::Value::text("expected ping")),
    ///     };
    ///     unsafe { emit(context, &reply) };
    ///     status
    /// }
    ///
    /// let descriptor = abi::Provider {
    ///     version: abi::VERSION,
    ///     size: size_of::<abi::Provider>(),
    ///     module: abi::Bytes::new(b"demo"),
    ///     declarations: abi::Bytes::new(b"pub ping: ()"),
    ///     call: Some(call),
    /// };
    ///
    /// // The descriptor borrows byte literals and the callback has no state.
    /// let provider = unsafe { Provider::new(&descriptor) }.unwrap();
    /// assert_eq!(provider.module(), "demo");
    ///
    /// let older = abi::Provider { version: 1, ..descriptor };
    /// let result = unsafe { Provider::new(&older) };
    /// assert!(matches!(result, Err(Error::Version(1))));
    /// ```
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
        if descriptor.version != abi::VERSION {
            return Err(Error::Version(descriptor.version));
        }
        if descriptor.size != size_of::<abi::Provider>() {
            return Err(Error::DescriptorSize(descriptor.size));
        }
        if descriptor.call.is_none() {
            return Err(Error::MissingCall);
        }
        let module = unsafe { values::text(descriptor.module)? }.to_owned();
        let source =
            unsafe { values::text(descriptor.declarations)? }.to_owned();
        if let Err(errors) = Declarations::new().module(&module, &source) {
            return Err(Error::Declarations {
                module,
                source,
                errors,
            });
        }
        Ok(Self {
            descriptor,
            module,
            source,
            _local: PhantomData,
        })
    }

    /// Register the checked API without replacing another host's module.
    ///
    /// # Example
    ///
    /// Register the provider from [`Self::new`] twice in the same set.
    ///
    /// ```
    /// use fipe_ffi::Error;
    /// use fipe_semantic::decl::Declarations;
    /// # use fipe_ffi::{abi, Provider};
    /// # use std::{ffi::c_void, ptr};
    /// #
    /// # unsafe extern "C" fn call(
    /// #     name: abi::Bytes, _: *const abi::Value, count: usize,
    /// #     emit: abi::Emit, context: *mut c_void,
    /// # ) -> u32 {
    /// #     // The adapter lends the label. Ping takes no arguments.
    /// #     let label = ptr::slice_from_raw_parts(name.data, name.len);
    /// #     let (status, reply) = match (unsafe { label.as_ref() }, count) {
    /// #         (Some(b"ping"), 0) => (0, abi::Value::default()),
    /// #         _ => (1, abi::Value::text("expected ping")),
    /// #     };
    /// #     unsafe { emit(context, &reply) };
    /// #     status
    /// # }
    /// #
    /// # let descriptor = abi::Provider {
    /// #     version: abi::VERSION,
    /// #     size: size_of::<abi::Provider>(),
    /// #     module: abi::Bytes::new(b"demo"),
    /// #     declarations: abi::Bytes::new(b"pub ping: ()"),
    /// #     call: Some(call),
    /// # };
    /// # let provider = unsafe { Provider::new(&descriptor) }.unwrap();
    ///
    /// let mut declarations = Declarations::new();
    /// provider.register(&mut declarations).unwrap();
    /// let result = provider.register(&mut declarations);
    /// assert!(matches!(result,
    ///     Err(Error::RegisteredModule(name)) if name == "demo"));
    /// ```
    ///
    /// # Errors
    /// An existing module or declarations incompatible with this host.
    pub fn register(
        &self,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        if declarations.get_module(&self.module).is_some() {
            return Err(Error::RegisteredModule(self.module.clone()));
        }
        declarations
            .module(&self.module, &self.source)
            .map_err(|errors| Error::Declarations {
                module: self.module.clone(),
                source: self.source.clone(),
                errors,
            })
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
    /// # Example
    ///
    /// The provider from [`Self::new`] refuses a file request before
    /// looking up a declaration or invoking the callback.
    ///
    /// ```
    /// use fipe_embed::embed::Request;
    /// use fipe_ffi::Error;
    /// use fipe_hir::hir::Tables;
    /// # use fipe_ffi::{abi, Provider};
    /// # use std::{ffi::c_void, ptr};
    /// #
    /// # unsafe extern "C" fn call(
    /// #     name: abi::Bytes, _: *const abi::Value, count: usize,
    /// #     emit: abi::Emit, context: *mut c_void,
    /// # ) -> u32 {
    /// #     // The adapter lends the label. Ping takes no arguments.
    /// #     let label = ptr::slice_from_raw_parts(name.data, name.len);
    /// #     let (status, reply) = match (unsafe { label.as_ref() }, count) {
    /// #         (Some(b"ping"), 0) => (0, abi::Value::default()),
    /// #         _ => (1, abi::Value::text("expected ping")),
    /// #     };
    /// #     unsafe { emit(context, &reply) };
    /// #     status
    /// # }
    /// #
    /// # let descriptor = abi::Provider {
    /// #     version: abi::VERSION,
    /// #     size: size_of::<abi::Provider>(),
    /// #     module: abi::Bytes::new(b"demo"),
    /// #     declarations: abi::Bytes::new(b"pub ping: ()"),
    /// #     call: Some(call),
    /// # };
    /// # let mut provider = unsafe { Provider::new(&descriptor) }.unwrap();
    ///
    /// let file = Request::File { stem: "math".into() };
    /// let result = provider.call(&file, &Tables::default());
    /// assert!(matches!(result,
    ///     Err(Error::FileRequest(stem)) if stem == "math"));
    /// ```
    ///
    /// # Errors
    /// A different module, unsupported values, malformed reply, or host Fault.
    pub fn call(
        &mut self,
        request: &Request,
        tables: &Tables,
    ) -> Result<Value, Error> {
        match request {
            Request::Call {
                declaration,
                arguments,
                ..
            } => self.invoke(*declaration, arguments, tables),
            Request::File { stem } => Err(Error::FileRequest(stem.clone())),
        }
    }

    /// Handle a [`HostCall`] dispatched by a checked machine. The handlers
    /// built by [`Provider::bind`] borrow this provider and pass the call
    /// here after checking that it matches the offer.
    ///
    /// The call supplies the declaration, arguments and tables used for
    /// the same scalar checks and conversions as [`Provider::call`]. The
    /// caller must still submit the reply to the machine for validation.
    ///
    /// # Errors
    /// Returns an error for an unknown declaration, a different module,
    /// unsupported arguments or result type, a malformed reply or a
    /// fault reported by the provider.
    pub fn handle(&self, host_call: &HostCall<'_>) -> Result<Value, Error> {
        self.invoke(
            host_call.declaration(),
            host_call.arguments(),
            host_call.tables(),
        )
    }

    /// Build an [`Offer`] for each named external declaration of this
    /// provider's module in `checked_declarations`. Each handler borrows
    /// this provider and ignores the `H` passed to `CheckedMachine::dispatch`.
    /// A different provider of the same Rust type cannot serve the call.
    ///
    /// `Offers::new` checks the full declaration at each offer's selector
    /// before any callback runs. It refuses a change of member, module,
    /// arity or scalar type tag, even a change in range alone (such as
    /// `U8` in place of `Integer`).
    /// Each handler also checks the label, module and scalar tags before
    /// calling native code. A mismatch gives [`Error::Mismatch`], a
    /// defence in depth after `Offers::new`. If a run can reach a member
    /// without an offer, admission returns `MissingMember` before any
    /// callback runs.
    ///
    /// Static linking only: the descriptor's code must stay loaded for `'p`.
    /// Dynamic unloading is not qualified.
    ///
    /// # Example
    ///
    /// The host expects `demo.pong` but the provider from [`Self::new`]
    /// declares only `demo.ping`. The comparison identifies the missing
    /// member by its index in the host declarations.
    ///
    /// ```
    /// use fipe_base::meter::declarations;
    /// use fipe_ffi::Error;
    /// use fipe_host_contract::CheckedDeclarations;
    /// use fipe_semantic::decl::Declarations;
    /// # use fipe_ffi::{abi, Provider};
    /// # use std::{ffi::c_void, ptr};
    /// #
    /// # unsafe extern "C" fn call(
    /// #     name: abi::Bytes, _: *const abi::Value, count: usize,
    /// #     emit: abi::Emit, context: *mut c_void,
    /// # ) -> u32 {
    /// #     // The adapter lends the label. Ping takes no arguments.
    /// #     let label = ptr::slice_from_raw_parts(name.data, name.len);
    /// #     let (status, reply) = match (unsafe { label.as_ref() }, count) {
    /// #         (Some(b"ping"), 0) => (0, abi::Value::default()),
    /// #         _ => (1, abi::Value::text("expected ping")),
    /// #     };
    /// #     unsafe { emit(context, &reply) };
    /// #     status
    /// # }
    /// #
    /// # let descriptor = abi::Provider {
    /// #     version: abi::VERSION,
    /// #     size: size_of::<abi::Provider>(),
    /// #     module: abi::Bytes::new(b"demo"),
    /// #     declarations: abi::Bytes::new(b"pub ping: ()"),
    /// #     call: Some(call),
    /// # };
    /// # let provider = unsafe { Provider::new(&descriptor) }.unwrap();
    ///
    /// let mut declarations = Declarations::new();
    /// declarations.module("demo", "pub pong: ()").unwrap();
    /// let checked = CheckedDeclarations::check(
    ///     &declarations, &[], declarations::Limits::default(),
    /// ).unwrap();
    ///
    /// let result = provider.bind::<()>(&checked, &["pong"]);
    /// let Err(Error::Compatibility(cause)) = result else {
    ///     panic!("expected a missing member");
    /// };
    /// assert_eq!(cause, declarations::Error::MissingMember { required: 0 });
    /// assert_eq!(cause.entry().id, "ADM029");
    /// ```
    ///
    /// # Errors
    /// Returns an error if a name is repeated or does not select an
    /// external declaration of this module, if the declaration differs
    /// from the provider's, or if a parameter or result falls outside the
    /// scalar ABI. An error leaves nothing bound and calls no callback.
    pub fn bind<'p, H: 'p>(
        &'p self,
        checked_declarations: &CheckedDeclarations,
        members: &[&str],
    ) -> Result<Vec<Offer<'p, H>>, Error> {
        let mut own = Declarations::new();
        self.register(&mut own)?;
        let own = CheckedDeclarations::check(
            &own,
            &[],
            declarations::Limits::default(),
        )
        .map_err(Error::Check)?;
        for (index, name) in members.iter().enumerate() {
            if members[..index].contains(name) {
                return Err(Error::RepeatedMember((*name).to_owned()));
            }
        }
        let origin = Origin::Host(self.module.clone());
        members
            .iter()
            .map(|name| {
                let mut found = checked_declarations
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
                let (Some(declaration), None) = (
                    found.next().and_then(|selector| {
                        checked_declarations.declaration(selector)
                    }),
                    found.next(),
                ) else {
                    return Err(Error::MemberSelection {
                        module: self.module.clone(),
                        member: (*name).to_owned(),
                    });
                };
                let selector = declaration.selector();
                own.compatible(
                    checked_declarations,
                    &[selector],
                    declarations::Limits::default(),
                )
                .map_err(Error::Compatibility)?;
                let tags = scalar_scheme(
                    &checked_declarations.members()[selector].scheme,
                )?;
                let member = (*name).to_owned();
                Ok(offers::Offer::new(
                    declaration,
                    Transport::Scalar,
                    move |_: &mut H, call| {
                        check_binding(
                            &member,
                            &tags,
                            self.signature(call.declaration(), call.tables()),
                        )?;
                        self.handle(&call)
                    },
                ))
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
            .ok_or(Error::DeclarationIndex(declaration))?;
        let module = tables
            .namespaces
            .get(declared.namespace)
            .ok_or(Error::NamespaceIndex(declared.namespace))?;
        if module != &self.module {
            return Err(Error::ProviderModule {
                expected: self.module.clone(),
                actual: module.clone(),
            });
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
            return Err(Error::ArgumentCount {
                expected: tags.len(),
                actual: arguments.len(),
            });
        }
        let arguments = arguments
            .iter()
            .zip(tags)
            .map(|(value, tag)| values::encode(value, tag))
            .collect::<Result<Vec<_>, _>>()?;
        let mut reply = Reply::default();
        // Registration establishes callback validity; all borrowed storage lives through emit.
        let status = unsafe {
            self.descriptor.call.ok_or(Error::MissingCall)?(
                abi::Bytes::new(label.as_bytes()),
                arguments.as_ptr(),
                arguments.len(),
                emit,
                (&raw mut reply).cast(),
            )
        };
        reply.finish(status)
    }
}

// A declaration outside this module or the scalar ABI cannot be the
// bound member, even if its label matches.
fn check_binding(
    member: &str,
    tags: &[u32],
    signature: Result<(&str, Vec<u32>), Error>,
) -> Result<(), Error> {
    if signature.is_ok_and(|(label, called)| label == member && called == tags)
    {
        Ok(())
    } else {
        Err(Error::Mismatch {
            member: member.to_owned(),
        })
    }
}

/// Refuse at bind time what `invoke` would refuse at call time: a generic
/// member or a type outside `()`, `Integer`, `F64` and `String`. A refinement
/// such as `I64` is carried by its meaning, as it is after lowering.
/// Returns the tags `signature` gives the lowered declaration.
fn scalar_scheme(scheme: &types::Scheme) -> Result<Vec<u32>, Error> {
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
                    _ => Err(Error::DeclarationType),
                }
            }
            types::Type::Named { .. }
            | types::Type::Number(_)
            | types::Type::Var(_)
            | types::Type::Rigid(_)
            | types::Type::Sum(_)
            | types::Type::Tuple(_)
            | types::Type::Either(_)
            | types::Type::Both(_)
            | types::Type::Not(_)
            | types::Type::Array { .. }
            | types::Type::Function { .. } => Err(Error::DeclarationType),
        }
    }
    if !scheme.variables.is_empty() {
        return Err(Error::GenericMember);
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

#[derive(Default)]
struct Reply {
    value: Option<Result<Value, Error>>,
    duplicate: bool,
}

impl Reply {
    fn finish(self, status: u32) -> Result<Value, Error> {
        if self.duplicate {
            return Err(Error::RepeatedReply);
        }
        let value = self.value.ok_or(Error::MissingReply)??;
        match status {
            0 => Ok(value),
            1 => {
                let Value::Text(message) = value else {
                    return Err(Error::FaultType);
                };
                Err(Error::Host((*message).clone()))
            }
            _ => Err(Error::CallStatus(status)),
        }
    }

    // The provider lends the value and any selected text through this call.
    unsafe fn record(&mut self, value: *const abi::Value) -> u32 {
        if self.value.is_some() {
            self.duplicate = true;
            return 1;
        }
        let result = unsafe { values::slice(value, 1) }
            .and_then(|values| unsafe { values::decode(&values[0]) });
        let status = u32::from(result.is_err());
        self.value = Some(result);
        status
    }
}

unsafe extern "C" fn emit(
    context: *mut c_void,
    value: *const abi::Value,
) -> u32 {
    // The context is created by call and is never exposed beyond its duration.
    let reply = unsafe { &mut *context.cast::<Reply>() };
    unsafe { reply.record(value) }
}

#[cfg(test)]
mod tests;
