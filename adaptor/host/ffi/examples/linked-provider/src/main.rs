//! The host pairs linked scalar providers with their declarations offline.
#![deny(clippy::wildcard_enum_match_arm)]

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Executable, Limits, OfferLimits,
        Offers, ProducerLimits, RunLimits,
    },
    check,
    decl::{self, Declarations},
    embed::Reply,
    error::{nat, needs_field_escape},
    resolve::Origin,
    token::Source,
    value::Value,
    vm::Stop,
};
use fipe_ffi::{abi, Provider};
use fipe_linked_rust_provider as rust_provider;
use std::{
    env,
    ffi::OsStr,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    path::Path,
    process::ExitCode,
    rc::Rc,
};

const MODULE: &str = "proof.ops";
const SCRIPT: &str = "use proof.ops\n(ops.integer 42, ops.text \"hello\")";
const MEMBERS: [&str; 3] = ["integer", "text", "fail"];

extern "C" {
    fn linked_c_descriptor() -> abi::Provider;
    #[cfg(test)]
    fn linked_c_calls() -> usize;
}

#[derive(Clone, Copy)]
enum Language {
    C,
    Rust,
}
impl Language {
    fn descriptor(self) -> abi::Provider {
        match self {
            // This descriptor and all its buffers/callbacks are in the linked image.
            Self::C => unsafe { linked_c_descriptor() },
            Self::Rust => rust_provider::descriptor(),
        }
    }
}

// Keep each argument on one line, including paths with non-UTF-8 bytes.
fn argument(arg: &OsStr) -> String {
    let mut text = String::from("'");
    for chunk in arg.as_encoded_bytes().utf8_chunks() {
        for ch in chunk.valid().chars() {
            if needs_field_escape(ch) || matches!(ch, '\\' | '\'') {
                text.extend(ch.escape_default());
            } else {
                text.push(ch);
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(text, "\\x{byte:02x}");
        }
    }
    text.push('\'');
    text
}

fn snapshot(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err(format!(
            "{}: declaration file path must be absolute, received {}",
            nat::SNAPSHOT_PATH.label(),
            argument(path.as_os_str())
        ));
    }
    let bytes = fs::read(path).map_err(|error| {
        format!(
            "{}: cannot read declaration file {}: {}",
            nat::SNAPSHOT_READ.label(),
            argument(path.as_os_str()),
            nat::visible(&error.to_string())
        )
    })?;
    check_text(&bytes).map_err(|message| {
        format!("{}: {message}", argument(path.as_os_str()))
    })?;
    Ok(bytes)
}

fn check_text(bytes: &[u8]) -> Result<(), String> {
    std::str::from_utf8(bytes).map(|_| ()).map_err(|error| {
        format!(
            "{}: declaration file must be UTF-8 at byte {}",
            nat::SNAPSHOT_UTF8.label(),
            error.valid_up_to()
        )
    })
}

fn paired<'a>(
    descriptor: &'a abi::Provider,
    module: &str,
    saved: &[u8],
) -> Result<Provider<'a>, String> {
    check_text(saved)?;
    // All callers supply immutable linked descriptors; tests change only valid
    // static metadata or version/size. Code and buffers outlive the Provider.
    let provider = unsafe { Provider::new(descriptor) }
        .map_err(|error| error.diagnostic())?;
    if provider.module() != module {
        return Err(format!(
            "{}: selected module `{}` but the provider declares `{}`",
            nat::SNAPSHOT_MODULE.label(),
            nat::visible(module),
            nat::visible(provider.module())
        ));
    }
    if provider.declarations().as_bytes() != saved {
        return Err(format!(
            "{}: provider declarations do not match saved declaration file bytes",
            nat::SNAPSHOT_CONTENT.label()
        ));
    }
    Ok(provider)
}

fn check_diagnostic(
    error: &check::Error,
    source: &str,
    provider: &Provider<'_>,
) -> String {
    let (origin, span, message) = error.diagnostic();
    let message = decl::visible(&message);
    let (name, text) = match &origin {
        Origin::This => ("main", Some(source)),
        Origin::Host(name) => (
            name.as_str(),
            (name == provider.module()).then(|| provider.declarations()),
        ),
        Origin::Prelude => ("prelude", Some(decl::prelude_source())),
        Origin::Commands => ("commands", None),
        Origin::File(stem) => (stem.as_str(), None),
        Origin::Line(index) => {
            return format!(
                "check: session line {}: {message}",
                index.saturating_add(1)
            )
        }
    };
    let name = decl::visible(name);
    let Some(text) = text else {
        return format!("check: {name}: {message}");
    };
    let (line, column) = Source::new(text).line_col(span.start);
    format!("check: {name}:{line}:{column}: {message}")
}

/// Run `source` with offers for just the members in `bound`. Each handler
/// borrows this provider. Admission refuses a run that can reach any
/// other member before a callback can run.
fn execute(
    provider: &Provider<'_>,
    source: &str,
    bound: &[&str],
) -> Result<Value, String> {
    let mut declarations = Declarations::new();
    provider
        .register(&mut declarations)
        .map_err(|error| error.diagnostic())?;
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .map_err(|error| format!("declarations: {}", error.diagnostic()))?;
    let offer_rows = provider
        .bind(&checked_declarations, bound)
        .map_err(|error| error.diagnostic())?;
    let offers =
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .map_err(|error| {
            format!("the host's offers were refused: {}", error.diagnostic())
        })?;
    let report = Executable::check_script(
        source,
        "main",
        Vec::new(),
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .map_err(|error| format!("check: {}", error.diagnostic()))?;
    if !report.diagnostics().is_empty() {
        return Err(report
            .diagnostics()
            .iter()
            .map(|error| check_diagnostic(error, source, provider))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let code = report.into_executable().ok_or_else(|| {
        format!("check: {}: no executable", nat::DEFECT.label())
    })?;
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::new(offers), Some(10_000));
    machine
        .begin(&code, limits)
        .map_err(|error| format!("refused: {}", error.diagnostic()))?;
    loop {
        match machine
            .next_stop(limits)
            .map_err(|error| error.diagnostic().to_string())?
        {
            Stop::Request(_) => {
                // The handlers borrow the provider and ignore the host passed at dispatch.
                let (call, result) = machine
                    .dispatch(&mut (), limits)
                    .map_err(|error| error.diagnostic().to_string())?
                    .into_parts();
                // The program receives the original message.
                let reply =
                    Reply::Value(result.map_err(|error| error.to_string()));
                machine.answer(&call, reply, limits).map_err(|error| {
                    format!("reply: {}", error.diagnostic())
                })?;
            }
            Stop::Done(result) => {
                return result.map_err(|fault| {
                    let view = machine
                        .view()
                        .expect("a finished run keeps its tables");
                    let tables = view.tables();
                    format!(
                        "fault in {} at {}..{}: {}",
                        nat::visible(&tables.namespaces[fault.namespace]),
                        fault.span.start,
                        fault.span.end,
                        fault.reason.labelled(tables)
                    )
                })
            }
            Stop::Before(_) | Stop::After(..) => {}
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err(format!(
            "{}: usage: fipe-linked-provider-example c|rust ABSOLUTE_API_PATH",
            nat::LINKED_ARGUMENTS.label()
        ));
    }
    let language = match args[0].to_str() {
        Some("c") => Language::C,
        Some("rust") => Language::Rust,
        _ => {
            return Err(format!(
                "{}: expected c or rust, received {}",
                nat::LINKED_PROVIDER.label(),
                argument(&args[0])
            ))
        }
    };
    let saved = snapshot(Path::new(&args[1]))?;
    let descriptor = language.descriptor();
    let provider = paired(&descriptor, MODULE, &saved)?;
    let result = execute(&provider, SCRIPT, &MEMBERS)?;
    // This fixed script returns ordinary scalars; no live metadata is inspected.
    let Value::Tuple(values) = result else {
        return Err(format!(
            "{}: expected a tuple from the linked example",
            nat::DEFECT.label()
        ));
    };
    let expected = [Value::Int(42), Value::text("hello")];
    if values.as_slice() != expected {
        let mut message =
            format!("{}: expected 42 and 'hello'", nat::LINKED_RESULT.label());
        if let [Value::Int(number), Value::Text(text)] = values.as_slice() {
            let _ = write!(
                message,
                ", received {number} and {}",
                argument(OsStr::new(text.as_str()))
            );
        }
        return Err(message);
    }
    println!("42\nhello");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // Keep the refusal status even if the reader has closed the pipe.
            let _ = writeln!(io::stderr().lock(), "{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
