//! Handlers that are Rust functions with plain argument and result types.
use super::offers::{HostCall, Offer, Transport};
use crate::{
    hir, resolve::Origin, types::Type, value::Value, CheckedDeclaration,
};
use alloc::{
    format,
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;
use fipe_base::error::{adm, Entry};

/// A Rust type that stands for one fipe type in the signature of a
/// [`HostFunction`].
///
/// It is implemented for `()`, `bool` (`Bool`), `i64` (`Integer`), `f64`
/// (`F64`) and `String`. A host can implement it for a type of its own, for
/// example one of its records.
pub trait HostValue: Sized {
    /// The fipe type a declaration must have at this place. A declared type
    /// with a limit, such as `U8`, counts as the type below it.
    fn declared() -> Type;
    /// The Rust value of an argument of that type.
    ///
    /// # Errors
    ///
    /// The text of the fault when this Rust type cannot hold the value.
    fn from_value(value: &Value) -> Result<Self, String>;
    /// The reply, for a call whose result type is `ty`.
    ///
    /// # Errors
    ///
    /// The text of the fault when fipe has no such value.
    fn into_value(self, ty: &hir::Type) -> Result<Value, String>;
}

fn prelude(name: &str) -> Type {
    Type::named(Origin::Prelude, name, Vec::new())
}

fn other<T>() -> Result<T, String> {
    Err("the value does not have its declared type".to_string())
}

impl HostValue for () {
    fn declared() -> Type {
        Type::Unit
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        if matches!(value, Value::Unit) {
            Ok(())
        } else {
            other()
        }
    }
    fn into_value(self, _: &hir::Type) -> Result<Value, String> {
        Ok(Value::Unit)
    }
}

impl HostValue for bool {
    fn declared() -> Type {
        prelude("Bool")
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        // `True` is constructor 0, as in `Prelude::bool`.
        if let Value::Record(record) = value {
            Ok(record.constructor == 0)
        } else {
            other()
        }
    }
    fn into_value(self, ty: &hir::Type) -> Result<Value, String> {
        let hir::Type::Meaning { index, .. } = ty else {
            return other();
        };
        Ok(Value::Record(Rc::new(crate::value::Record {
            meaning: *index,
            constructor: usize::from(!self),
            fields: Vec::new(),
        })))
    }
}

impl HostValue for i64 {
    fn declared() -> Type {
        prelude("Integer")
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Int(n) => Ok(*n),
            Value::Big(_) => Err("an integer does not fit 64 bits".to_string()),
            _ => other(),
        }
    }
    fn into_value(self, _: &hir::Type) -> Result<Value, String> {
        Ok(Value::Int(self))
    }
}

impl HostValue for f64 {
    fn declared() -> Type {
        prelude("F64")
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        if let Value::F64(n) = value {
            Ok(*n)
        } else {
            other()
        }
    }
    fn into_value(self, _: &hir::Type) -> Result<Value, String> {
        if self.is_finite() {
            Ok(Value::F64(self))
        } else {
            Err(format!("{self} is not a finite number"))
        }
    }
}

impl HostValue for String {
    fn declared() -> Type {
        prelude("String")
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        if let Value::Text(text) = value {
            Ok(Self::clone(text))
        } else {
            other()
        }
    }
    fn into_value(self, _: &hir::Type) -> Result<Value, String> {
        Ok(Value::Text(Rc::new(self)))
    }
}

/// A Rust function `Fn(&mut H, A, B, ..) -> Result<T, String>` with at most
/// four arguments after the host.
///
/// Its arguments and result are [`HostValue`]s. An `Err` is a fault at the
/// call. `Args` is the tuple of its argument types, found by the compiler.
#[diagnostic::on_unimplemented(
    message = "this is not a function that `Offer::function` can offer",
    label = "expected `Fn(&mut H, ..) -> Result<_, String>` with at most four arguments, each type `()`, `bool`, `i64`, `f64`, `String` or a `HostValue`; otherwise use `Offer::new`"
)]
pub trait HostFunction<H, Args> {
    /// The fipe types of the arguments and of the result.
    fn stated(&self) -> (Vec<Type>, Type);
    /// Read the arguments, call the function and build the reply.
    ///
    /// # Errors
    ///
    /// The text of the fault.
    fn call(&self, host: &mut H, call: &HostCall<'_>) -> Result<Value, String>;
}

macro_rules! host_function {
    ($($argument:ident $value:ident)*) => {
        impl<Function, H, T: HostValue, $($argument: HostValue),*>
            HostFunction<H, ($($argument,)*)> for Function
        where
            Function: Fn(&mut H, $($argument),*) -> Result<T, String>,
        {
            fn stated(&self) -> (Vec<Type>, Type) {
                (
                    alloc::vec![$($argument::declared()),*],
                    T::declared(),
                )
            }
            fn call(
                &self,
                host: &mut H,
                call: &HostCall<'_>,
            ) -> Result<Value, String> {
                let [$($value),*] = call.arguments() else {
                    return other();
                };
                self(host, $($argument::from_value($value)?),*)?
                    .into_value(call.result())
            }
        }
    };
}
host_function!();
host_function!(A a);
host_function!(A a B b);
host_function!(A a B b C c);
host_function!(A a B b C c D d);

impl<'handler, H, R> Offer<'handler, H, R> {
    /// An offer whose handler is a Rust function with plain types, such as
    /// `|host: &mut H, name: String, count: i64| Ok(true)`.
    ///
    /// The function's types are compared with the declaration here, before
    /// any script runs. A declaration `A -> B -> T` takes a function with
    /// the arguments `A` and `B`; `() -> T` takes one `()` argument, and a
    /// member that is no function takes none. An `Err` is a fault at the
    /// call. The transport follows from the types.
    ///
    /// Two things are found only at the call, each a fault: an `Integer`
    /// argument that does not fit 64 bits, and a NaN or infinity returned as
    /// `F64`. A reply outside the limit of a declared type such as `U8` is
    /// a fault of the program, as from any handler.
    ///
    /// Use [`Offer::new`] for resources, functions, type parameters, one
    /// closure for many members and a reply that comes later.
    ///
    /// # Errors
    ///
    /// A [`HandlerMismatch`] when the function's types are not the declared
    /// ones.
    pub fn function<Args>(
        member: CheckedDeclaration,
        function: impl HostFunction<H, Args> + 'handler,
    ) -> Result<Self, HandlerMismatch>
    where
        R: From<Result<Value, String>>,
    {
        let source = &member.contract.members()[0];
        let (parameters, result) = function.stated();
        let transport = if parameters.iter().chain([&result]).all(scalar) {
            Transport::Scalar
        } else {
            Transport::Value
        };
        if !fits(&source.scheme.ty, &parameters, &result) {
            let stated = parameters
                .into_iter()
                .rev()
                .fold(result, |result, parameter| {
                    Type::function(parameter, result)
                });
            return Err(HandlerMismatch {
                member: source.member.name.clone(),
                declared: source.scheme.ty.beside(&stated).to_string(),
                handler: stated.beside(&source.scheme.ty).to_string(),
            });
        }
        Ok(Self::new(member, transport, move |host, call| {
            function.call(host, &call).into()
        }))
    }
}

/// The type below every limit of `ty`.
fn plain(mut ty: &Type) -> &Type {
    while let Type::Limited { meaning, .. } = ty {
        ty = meaning;
    }
    ty
}

/// Whether a call of a member of type `declared` passes exactly `parameters`
/// and expects `result`.
fn fits(mut declared: &Type, parameters: &[Type], result: &Type) -> bool {
    for stated in parameters {
        let Type::Function {
            parameter,
            result: rest,
        } = declared
        else {
            return false;
        };
        if plain(parameter) != stated {
            return false;
        }
        declared = rest;
    }
    // A call passes an argument for every arrow of the declared type, so a
    // function that returns a function never fits.
    let declared = plain(declared);
    !matches!(declared, Type::Function { .. }) && declared == result
}

/// Whether `Transport::Scalar` can carry a value of this type.
fn scalar(ty: &Type) -> bool {
    match ty {
        Type::Unit => true,
        Type::Named { name, arguments } => {
            arguments.is_empty()
                && name.origin == Origin::Prelude
                && ["Bool", "Integer", "F32", "F64", "String"]
                    .contains(&name.name.as_str())
        }
        _ => false,
    }
}

/// The types of a function given to [`Offer::function`] are not those of the
/// declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandlerMismatch {
    /// The name of the declared member.
    pub member: String,
    /// Its declared type, as fipe writes it.
    pub declared: String,
    /// The fipe type the function stands for.
    pub handler: String,
}
impl HandlerMismatch {
    /// The catalogue entry for this error.
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        &adm::HANDLER_TYPE
    }
}
impl fmt::Display for HandlerMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is declared `{}`, but its handler is `{}`; change one of \
             the two, or use `Offer::new`",
            self.member, self.declared, self.handler
        )
    }
}
impl core::error::Error for HandlerMismatch {}
