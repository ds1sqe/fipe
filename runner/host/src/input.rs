#![deny(clippy::wildcard_enum_match_arm)]

use crate::Refusal;
use fipe_admit::admit::InputDescriptor;
use fipe_base::error;
use fipe_embed::embed::run;
use fipe_hir::hir::{self, Tables};
use fipe_mir::mir::Program;
use fipe_value::value::Value;
use std::io::Read;

/// The host input the program's last line takes: none when it is not
/// a function, the input read as text or bytes for a `String` or
/// `Vec<U8>` spot.
///
/// ```
/// use fipe_check::check;
/// use fipe_host_runner::input;
/// use fipe_value::value::Value;
/// let module = fipe_parse::parse::parse(fipe_lex::lex::lex(
///     "f: String -> String = s => s\nf"
/// )).unwrap();
/// let unit = check::check(&module, &fipe_host::declarations(), &[], Default::default()).unwrap();
/// let program = check::program(&unit);
/// let value = input(&program, &mut &b"hello"[..]).unwrap();
/// assert_eq!(value, Some(Value::text("hello")));
/// ```
///
/// # Errors
/// The refusal's reason: any other open spot, several, input that
/// cannot be read, or input that is not UTF-8 for a `String` spot.
pub fn input(
    program: &Program,
    input: &mut dyn Read,
) -> Result<Option<Value>, String> {
    for_run(program, input).map_err(|(_, reason)| reason)
}

/// Keep the catalogue entry with the refusal until the runner prints it.
pub fn for_run(
    program: &Program,
    input: &mut dyn Read,
) -> Result<Option<Value>, (&'static error::Entry, String)> {
    let spot = match run::input_spot(program) {
        Ok(spot) => spot,
        Err(error) if error.spots == 0 => return Ok(None),
        Err(error) => return Err((error.entry(), error.to_string())),
    };
    read_spot(program, &spot, input)
        .map(Some)
        .map_err(|reason| (reason.entry(), reason.to_string()))
}

fn read_spot(
    program: &Program,
    spot: &hir::Type,
    input: &mut dyn Read,
) -> Result<Value, Refusal> {
    let tables = program.tables.borrow();
    let descriptor = match prelude_label(&tables, spot) {
        Some("String") => InputDescriptor::Text,
        // `U8` lowers to `Integer` with its limit as an entry, so a
        // `Vec<U8>` spot is a vector of integers here.
        Some("Vec")
            if matches!(spot, hir::Type::Meaning { arguments, .. }
                if arguments.first().and_then(|element| {
                    prelude_label(&tables, element)
                }) == Some("Integer")) =>
        {
            InputDescriptor::Bytes
        }
        _ => InputDescriptor::Other,
    };
    read_for_run(descriptor, input)
}

/// The host input for the spot admission describes, read once from
/// `input`: text or bytes. [`crate::HostRun::run`] reads its input this way.
///
/// ```
/// use fipe_admit::admit::InputDescriptor;
/// use fipe_host_runner::read_input;
/// let error = read_input(InputDescriptor::Text, &mut &b"\xff"[..]).unwrap_err();
/// assert_eq!(error, "the input is not UTF-8 text");
/// ```
///
/// # Errors
/// The refusal's reason: any other spot, input that cannot be read, or
/// input that is not UTF-8 for a text spot.
pub fn read_input(
    descriptor: InputDescriptor,
    input: &mut dyn Read,
) -> Result<Value, String> {
    read_for_run(descriptor, input).map_err(|reason| reason.to_string())
}

/// Read the input as [`read_input`] does, keeping the reason for a tool
/// that prints the refusal.
///
/// ```
/// use fipe_admit::admit::InputDescriptor;
/// use fipe_host_runner::{read_for_run, Refusal};
/// let mut input = &b"abc"[..];
/// assert_eq!(read_for_run(InputDescriptor::Other, &mut input), Err(Refusal::InputSpot));
/// assert_eq!(input, b"abc");
/// ```
///
/// # Errors
/// A spot of another type, a read error or text outside UTF-8.
pub fn read_for_run(
    descriptor: InputDescriptor,
    input: &mut dyn Read,
) -> Result<Value, Refusal> {
    match descriptor {
        InputDescriptor::Text => decode(input, true),
        InputDescriptor::Bytes => decode(input, false),
        // InputDescriptor::Other and future input forms stay unread.
        InputDescriptor::Other | _ => Err(Refusal::InputSpot),
    }
}

/// The whole input read once, as text or as bytes.
fn decode(input: &mut dyn Read, text: bool) -> Result<Value, Refusal> {
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .map_err(|error| Refusal::InputRead(error.to_string()))?;
    if text {
        String::from_utf8(bytes)
            .map(|text| Value::text(&text))
            .map_err(|_| Refusal::InputUtf8)
    } else {
        Ok(Value::bytes(&bytes))
    }
}

/// The label of a prelude meaning.
fn prelude_label<'t>(tables: &'t Tables, ty: &hir::Type) -> Option<&'t str> {
    let hir::Type::Meaning { index, .. } = ty else {
        return None;
    };
    let meaning = &tables.meanings[*index];
    (Some(meaning.namespace) == tables.prelude_namespace)
        .then_some(meaning.label.as_str())
}
