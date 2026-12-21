//! The words of a default that does not exist: the type that has none,
//! written as the language writes it, never as Rust prints the table
//! entry. A session slot is followed to the type it stands for; an
//! index that the tables do not hold reads as `_`.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::hir::{Tables, Type};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec::Vec,
};
use core::fmt::Write as _;

/// Why `ty` has no default, in one line.
pub(super) fn no_default(ty: &Type, tables: &Tables) -> String {
    match ty {
        Type::Parameter(_) => {
            String::from("no default for a type that is still a parameter")
        }
        Type::Session(slot) => session(*slot, tables),
        Type::Number(number) => format!("no default for the number {number}"),
        Type::Meaning { .. } => {
            format!("{} has no default", written(ty, tables))
        }
        Type::Unit
        | Type::Tuple(_)
        | Type::Array { .. }
        | Type::Function { .. }
        | Type::Packed(_)
        | Type::All(_)
        | Type::Not(_)
        | Type::Sum(_) => {
            format!("no default for the type {}", written(ty, tables))
        }
    }
}

/// A session slot is not followed when a default is made; say so, with
/// the type the slot stands for when the tables know it.
fn session(mut slot: usize, tables: &Tables) -> String {
    let mut seen = Vec::new();
    loop {
        seen.push(slot);
        match tables.session_meanings.get(slot) {
            Some(Some(Type::Session(next))) if seen.contains(next) => {
                return String::from(
                    "no default for a session type that leads round a ring of \
                     session types",
                );
            }
            Some(Some(Type::Session(next))) => slot = *next,
            Some(Some(fixed)) => {
                return format!(
                    "a default is not made for a session type; this one \
                     stands for {}",
                    written(fixed, tables)
                );
            }
            Some(None) | None => {
                return String::from(
                    "no default for a session type that is not fixed yet",
                );
            }
        }
    }
}

/// `ty` as the language writes it. A name that two modules give to
/// different meanings in `ty` carries its module, as the checker writes
/// it.
fn written(ty: &Type, tables: &Tables) -> String {
    let mut first = Writer::new(tables);
    let mut text = String::new();
    first.write(ty, &mut text);
    // Each label with the first module that gave it; a second module
    // makes the label a clash.
    let mut homes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut clashes = BTreeSet::new();
    for index in &first.used {
        let meaning = &tables.meanings[*index];
        let home = *homes
            .entry(meaning.label.as_str())
            .or_insert(meaning.namespace);
        if home != meaning.namespace {
            clashes.insert(meaning.label.as_str());
        }
    }
    if clashes.is_empty() {
        return text;
    }
    let mut second = Writer::new(tables);
    second.clashes = clashes;
    let mut text = String::new();
    second.write(ty, &mut text);
    text
}

/// The module written before a name, as the checker writes the origin
/// of the name. The entry has no module, and a session line is
/// `session[N]`. The tables keep no origin, so these two are known by
/// their labels, as elsewhere in the tools: the entry is `main` outside
/// every file, a line is `line N`.
fn module(tables: &Tables, namespace: usize) -> Option<String> {
    let label = tables.namespaces.get(namespace)?;
    if tables.is_file_namespace(namespace) {
        return Some(format!("{label}."));
    }
    if label == "main" {
        return None;
    }
    let line = label
        .strip_prefix("line ")
        .and_then(|number| number.parse::<usize>().ok());
    Some(line.map_or_else(
        || format!("{label}."),
        |number| format!("session[{number}]."),
    ))
}

struct Writer<'a> {
    tables: &'a Tables,
    /// Meanings written so far, in order.
    used: Vec<usize>,
    /// Labels written with their module.
    clashes: BTreeSet<&'a str>,
    /// Session slots being written, so a slot that holds itself ends.
    open: Vec<usize>,
}

impl<'a> Writer<'a> {
    const fn new(tables: &'a Tables) -> Self {
        Self {
            tables,
            used: Vec::new(),
            clashes: BTreeSet::new(),
            open: Vec::new(),
        }
    }

    /// The type a session slot stands for, following slots that stand
    /// for slots. A slot that is not fixed, or one already in `seen`,
    /// ends the walk and is returned as it is.
    fn follow<'t>(&self, mut ty: &'t Type, seen: &mut Vec<usize>) -> &'t Type
    where
        'a: 't,
    {
        while let Type::Session(slot) = ty {
            if seen.contains(slot) {
                break;
            }
            seen.push(*slot);
            match self.tables.session_meanings.get(*slot) {
                Some(Some(next)) => ty = next,
                Some(None) | None => break,
            }
        }
        ty
    }

    fn precedence(&self, ty: &Type) -> u8 {
        let mut seen = self.open.clone();
        match self.follow(ty, &mut seen) {
            Type::Function { .. } => 0,
            Type::Packed(_) => 1,
            Type::All(_) => 2,
            Type::Tuple(_) => 3,
            Type::Not(_) => 4,
            Type::Unit
            | Type::Parameter(_)
            | Type::Session(_)
            | Type::Number(_)
            | Type::Meaning { .. }
            | Type::Array { .. }
            | Type::Sum(_) => 5,
        }
    }

    fn group(&mut self, ty: &Type, grouped: bool, out: &mut String) {
        if grouped {
            out.push('(');
        }
        self.write(ty, out);
        if grouped {
            out.push(')');
        }
    }

    fn join(&mut self, parts: &[Type], by: &str, above: u8, out: &mut String) {
        if parts.is_empty() {
            out.push_str("()");
        }
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                out.push_str(by);
            }
            let grouped = self.precedence(part) < above;
            self.group(part, grouped, out);
        }
    }

    fn write(&mut self, ty: &Type, out: &mut String) {
        let mark = self.open.len();
        let ty = self.follow_open(ty);
        match ty {
            Type::Unit => out.push_str("()"),
            Type::Parameter(_) | Type::Session(_) => out.push('_'),
            Type::Number(number) => {
                let _ = write!(out, "{number}");
            }
            Type::Meaning { index, arguments } => {
                self.meaning(*index, arguments, out);
            }
            Type::Tuple(parts) => self.join(parts, " * ", 4, out),
            Type::Array { element, length } => {
                out.push('[');
                self.write(element, out);
                out.push_str("; ");
                self.write(length, out);
                out.push(']');
            }
            Type::Function { parameter, result } => {
                let grouped = self.precedence(parameter) == 0;
                self.group(parameter, grouped, out);
                out.push_str(" -> ");
                self.write(result, out);
            }
            Type::Packed(parts) => self.join(parts, " | ", 1, out),
            Type::All(parts) => self.join(parts, " & ", 2, out),
            Type::Not(inner) => {
                out.push('!');
                let grouped = self.precedence(inner) < 4;
                self.group(inner, grouped, out);
            }
            Type::Sum(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    if index > 0 {
                        out.push_str(" + ");
                    }
                    self.write(part, out);
                }
            }
        }
        self.open.truncate(mark);
    }

    /// `follow` that keeps the slots it passes open while the type is
    /// written.
    fn follow_open<'t>(&mut self, ty: &'t Type) -> &'t Type
    where
        'a: 't,
    {
        let mut seen = core::mem::take(&mut self.open);
        let followed = self.follow(ty, &mut seen);
        self.open = seen;
        followed
    }

    fn meaning(&mut self, index: usize, arguments: &[Type], out: &mut String) {
        let Some(meaning) = self.tables.meanings.get(index) else {
            out.push('_');
            return;
        };
        self.used.push(index);
        if self.clashes.contains(&meaning.label.as_str()) {
            if let Some(module) = module(self.tables, meaning.namespace) {
                out.push_str(&module);
            }
        }
        out.push_str(&meaning.label);
        if arguments.is_empty() {
            return;
        }
        out.push('<');
        for (position, argument) in arguments.iter().enumerate() {
            if position > 0 {
                out.push_str(", ");
            }
            self.write(argument, out);
        }
        out.push('>');
    }
}

#[cfg(test)]
#[path = "default_words_tests.rs"]
mod tests;
