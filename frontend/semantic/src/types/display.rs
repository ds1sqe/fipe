//! Formatting types, schemes and pairs of types in diagnostics.

use super::{Obligation, Scheme, Type, TypeName, Var};
use crate::resolve::Origin;
use alloc::{string::String, vec::Vec};
use core::fmt;

/// A type in the spec's syntax; its inference variables print as `a`,
/// `b`, … in order of appearance.
impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut variables = Vec::new();
        self.variables(&mut variables);
        write(self, f, &letters(&variables), &[])
    }
}

/// A scheme in the spec's syntax: `Add<b> a => a -> b -> a`, or
/// `a.age: b => b -> a -> Bool` for a member obligation, its quantified
/// variables named `a`, `b`, … in order, and any variable it does not
/// quantify by the letters after them.
impl fmt::Display for Scheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut variables = self.variables.clone();
        for obligation in &self.obligations {
            obligation.variables(&mut variables);
        }
        self.ty.variables(&mut variables);
        let names = letters(&variables);
        let mut remaining = Vec::new();
        for obligation in &self.obligations {
            let key = obligation.map(Clone::clone);
            if !remaining.iter().any(|o: &Obligation| match (o, &key) {
                (
                    Obligation::Member {
                        head: a,
                        name: b,
                        ty: c,
                        ..
                    },
                    Obligation::Member { head, name, ty, .. },
                ) => a == head && b == name && c == ty,
                (
                    Obligation::Claim {
                        head: a, class: b, ..
                    },
                    Obligation::Claim { head, class, .. },
                ) => a == head && b == class,
                _ => false,
            }) {
                remaining.push(key);
            }
        }
        remaining.sort_by_key(|o| matches!(o, Obligation::Claim { class: Type::Named { name, .. }, .. } if name.name == "Literal"));
        for (index, obligation) in remaining.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            match obligation {
                Obligation::Member { head, name, ty, .. } => {
                    write(head, f, &names, &[])?;
                    write!(f, ".{name}: ")?;
                    write(ty, f, &names, &[])?;
                }
                Obligation::Claim { head, class, .. } => {
                    write(class, f, &names, &[])?;
                    f.write_str(" ")?;
                    write(head, f, &names, &[])?;
                }
            }
        }
        if !self.obligations.is_empty() {
            f.write_str(" => ")?;
        }
        write(&self.ty, f, &names, &[])
    }
}

/// A type written beside another in one message, as [`Type::beside`]
/// makes it.
pub struct Beside<'a> {
    ty: &'a Type,
    other: &'a Type,
}

impl Type {
    /// This type written for a message that also names `other`: a name
    /// the two give to different declarations is written with its
    /// module, `primes.Prime` against this module's `Prime`.
    #[must_use]
    pub const fn beside<'a>(&'a self, other: &'a Self) -> Beside<'a> {
        Beside { ty: self, other }
    }

    /// The declared names in this type, each with its origin.
    fn declared<'a>(&'a self, out: &mut Vec<&'a TypeName>) {
        match self {
            Self::Unit | Self::Number(_) | Self::Var(_) | Self::Rigid(_) => {}
            Self::Named { name, arguments } => {
                out.push(name);
                for argument in arguments {
                    argument.declared(out);
                }
            }
            Self::Not(inner) => inner.declared(out),
            Self::Sum(parts)
            | Self::Tuple(parts)
            | Self::Either(parts)
            | Self::Both(parts) => {
                for p in parts {
                    p.declared(out);
                }
            }
            Self::Limited { name, .. } => name.declared(out),
            Self::Array { element, length } => {
                element.declared(out);
                length.declared(out);
            }
            Self::Function { parameter, result } => {
                parameter.declared(out);
                result.declared(out);
            }
        }
    }
}

impl fmt::Display for Beside<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut declared = Vec::new();
        self.ty.declared(&mut declared);
        self.other.declared(&mut declared);
        let mut clashes: Vec<String> = Vec::new();
        for (index, a) in declared.iter().enumerate() {
            let clash = declared[index + 1..]
                .iter()
                .any(|b| a.name == b.name && a.origin != b.origin);
            if clash && !clashes.contains(&a.name) {
                clashes.push(a.name.clone());
            }
        }
        let mut variables = Vec::new();
        self.ty.variables(&mut variables);
        write(self.ty, f, &letters(&variables), &clashes)
    }
}

fn letters(variables: &[Var]) -> Vec<(Var, String)> {
    variables
        .iter()
        .enumerate()
        .map(|(index, var)| (*var, letter(index)))
        .collect()
}

fn letter(index: usize) -> String {
    let mut name = String::new();
    let letter = u8::try_from(index % 26).unwrap_or(0) + b'a';
    name.push(char::from(letter));
    if index >= 26 {
        write_number(&mut name, index / 26);
    }
    name
}

fn write_number(out: &mut String, number: usize) {
    use fmt::Write as _;
    let _ = write!(out, "{number}");
}

/// Write `ty`; a declared name among `clashes` is written with its
/// module when that is another module.
fn precedence(ty: &Type) -> u8 {
    match ty {
        Type::Limited { name, .. } => precedence(name),
        Type::Function { .. } => 0,
        Type::Either(_) => 1,
        Type::Both(_) => 2,
        Type::Tuple(_) => 3,
        Type::Not(_) => 4,
        _ => 5,
    }
}

fn write(
    ty: &Type,
    f: &mut fmt::Formatter<'_>,
    names: &[(Var, String)],
    clashes: &[String],
) -> fmt::Result {
    match ty {
        Type::Unit => f.write_str("()"),
        Type::Number(n) => write!(f, "{n}"),
        Type::Sum(parts) => {
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    f.write_str(" + ")?;
                }
                write(part, f, names, clashes)?;
            }
            Ok(())
        }
        Type::Var(var) => match names.iter().find(|(v, _)| v == var) {
            Some((_, name)) => f.write_str(name),
            // Every variable is named before writing.
            None => f.write_str("_"),
        },
        Type::Rigid(name) => f.write_str(name),
        Type::Named { name, arguments } => {
            if clashes.contains(&name.name) {
                match &name.origin {
                    Origin::File(module) | Origin::Host(module) => {
                        write!(f, "{module}.")?;
                    }
                    Origin::Prelude => f.write_str("prelude.")?,
                    Origin::Commands => f.write_str("commands.")?,
                    Origin::This => {}
                    Origin::Line(index) => {
                        write!(f, "session[{}].", index + 1)?;
                    }
                }
            }
            f.write_str(&name.name)?;
            if arguments.is_empty() {
                return Ok(());
            }
            f.write_str("<")?;
            for (index, argument) in arguments.iter().enumerate() {
                if index > 0 {
                    f.write_str(", ")?;
                }
                write(argument, f, names, clashes)?;
            }
            f.write_str(">")
        }
        Type::Not(inner) => {
            f.write_str("!")?;
            write_grouped(inner, precedence(inner) < 4, f, names, clashes)
        }
        Type::Tuple(parts) => {
            for (index, part) in parts.iter().enumerate() {
                if index > 0 {
                    f.write_str(" * ")?;
                }
                write_grouped(part, precedence(part) <= 3, f, names, clashes)?;
            }
            Ok(())
        }
        Type::Either(parts) | Type::Both(parts) => {
            for (i, p) in parts.iter().enumerate() {
                if i > 0 {
                    f.write_str(if matches!(ty, Type::Both(_)) {
                        " & "
                    } else {
                        " | "
                    })?;
                }
                write_grouped(
                    p,
                    precedence(p) < precedence(ty),
                    f,
                    names,
                    clashes,
                )?;
            }
            Ok(())
        }
        Type::Limited { name, .. } => write(name, f, names, clashes),
        Type::Array { element, length } => {
            f.write_str("[")?;
            write(element, f, names, clashes)?;
            f.write_str("; ")?;
            write(length, f, names, clashes)?;
            f.write_str("]")
        }
        Type::Function { parameter, result } => {
            write_grouped(
                parameter,
                precedence(parameter) == 0,
                f,
                names,
                clashes,
            )?;
            f.write_str(" -> ")?;
            write(result, f, names, clashes)
        }
    }
}

fn write_grouped(
    ty: &Type,
    grouped: bool,
    f: &mut fmt::Formatter<'_>,
    names: &[(Var, String)],
    clashes: &[String],
) -> fmt::Result {
    if grouped {
        f.write_str("(")?;
    }
    write(ty, f, names, clashes)?;
    if grouped {
        f.write_str(")")?;
    }
    Ok(())
}
