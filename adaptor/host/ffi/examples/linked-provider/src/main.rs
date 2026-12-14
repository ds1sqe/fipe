//! The host pairs linked scalar providers with their declarations offline.
use fipe::{
    admit::{
        CheckedMachine, Executable, CheckedDeclarations, Limits, ProducerLimits, Offers,
        OfferLimits, RunLimits,
    },
    check,
    decl::Declarations,
    embed::Reply,
    value::Value,
    vm::Stop,
};
use fipe_ffi::{abi, Provider};
use fipe_linked_rust_provider as rust_provider;
use std::{env, fs, path::Path, rc::Rc};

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

fn snapshot(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err("interface path must be absolute".into());
    }
    let bytes = fs::read(path).map_err(|error| format!("cannot read interface: {error}"))?;
    std::str::from_utf8(&bytes).map_err(|_| "interface must be UTF-8".to_owned())?;
    Ok(bytes)
}

fn paired<'a>(
    descriptor: &'a abi::Provider,
    module: &str,
    saved: &[u8],
) -> Result<Provider<'a>, String> {
    std::str::from_utf8(saved).map_err(|_| "interface must be UTF-8".to_owned())?;
    // All callers supply immutable linked descriptors; tests change only valid
    // static metadata or version/size. Code and buffers outlive the Provider.
    let provider = unsafe { Provider::new(descriptor) }.map_err(|error| error.to_string())?;
    if provider.module() != module {
        return Err("provider module does not match selection".into());
    }
    if provider.declarations().as_bytes() != saved {
        return Err("provider declarations do not match saved interface bytes".into());
    }
    Ok(provider)
}

/// Run `source` with offers for just the members in `bound`. Each handler
/// borrows this provider. Admission refuses a run that can reach any
/// other member before a callback can run.
fn execute(provider: &Provider<'_>, source: &str, bound: &[&str]) -> Result<Value, String> {
    let mut declarations = Declarations::new();
    provider
        .register(&mut declarations)
        .map_err(|error| error.to_string())?;
    let checked_declarations = CheckedDeclarations::check(&declarations, &[], Limits::default())
        .map_err(|error| format!("interface: {error:?}"))?;
    let offer_rows = provider
        .bind(&checked_declarations, bound)
        .map_err(|error| error.to_string())?;
    let offers = Offers::new(checked_declarations, offer_rows, OfferLimits::default())
        .map_err(|error| format!("profile: {error:?}"))?;
    let report = Executable::check_script(
        source,
        "main",
        Vec::new(),
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .map_err(|error| format!("check: {error:?}"))?;
    let code = report
        .into_executable()
        .ok_or_else(|| "check: the script has diagnostics".to_owned())?;
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(Rc::new(offers), Some(10_000));
    machine
        .begin(&code, limits)
        .map_err(|error| format!("refused: {error:?}"))?;
    loop {
        match machine.next_stop(limits).map_err(|error| format!("{error:?}"))? {
            Stop::Request(_) => {
                // The handlers borrow the provider and ignore the host passed at dispatch.
                let (call, result) = machine
                    .dispatch(&mut (), limits)
                    .map_err(|error| format!("{error:?}"))?
                    .into_parts();
                let reply = Reply::Value(result.map_err(|error| error.to_string()));
                machine
                    .answer(&call, reply, limits)
                    .map_err(|error| format!("reply: {error:?}"))?;
            }
            Stop::Done(result) => {
                return result.map_err(|fault| {
                    let view = machine.view().expect("a finished run keeps its tables");
                    let tables = view.tables();
                    format!(
                        "fault in {} at {}..{}: {}",
                        tables.namespaces[fault.namespace],
                        fault.span.start,
                        fault.span.end,
                        fault.reason.describe(tables)
                    )
                })
            }
            Stop::Before(_) | Stop::After(..) => {}
        }
    }
}

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("usage: linked-provider-example c|rust ABSOLUTE_API_FIPI".into());
    }
    let language = match args[0].to_str() {
        Some("c") => Language::C,
        Some("rust") => Language::Rust,
        _ => return Err("expected c or rust".into()),
    };
    let saved = snapshot(Path::new(&args[1]))?;
    let descriptor = language.descriptor();
    let provider = paired(&descriptor, MODULE, &saved)?;
    let result = execute(&provider, SCRIPT, &MEMBERS)?;
    // This fixed script returns ordinary scalars; no live metadata is inspected.
    let Value::Tuple(values) = result else {
        return Err("expected tuple result".into());
    };
    let expected = [Value::Int(42), Value::text("hello")];
    if values.as_slice() != expected {
        return Err("unexpected provider result".into());
    }
    println!("42\nhello");
    Ok(())
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
