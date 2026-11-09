//! Explicit linked scalar providers: offline interface pairing is Host policy.
use fipe::{
    admission::{
        CheckedMachine, Executable, Interface, Limits, ProducerLimits, Profile,
        ProfileLimits, RunLimits,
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

/// Run `source` on the checked path. Only the members in `bound` get an
/// entry, and each entry borrows this exact provider; a run that reaches any
/// other member is refused before any callback.
fn execute(provider: &Provider<'_>, source: &str, bound: &[&str]) -> Result<Value, String> {
    let mut declarations = Declarations::new();
    provider
        .register(&mut declarations)
        .map_err(|error| error.to_string())?;
    let interface = Interface::check(&declarations, &[], Limits::default())
        .map_err(|error| format!("interface: {error:?}"))?;
    let entries = provider
        .bind(&interface, bound)
        .map_err(|error| error.to_string())?;
    let profile = Profile::new(interface, entries, ProfileLimits::default())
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
    let mut machine = CheckedMachine::new(Rc::new(profile), Some(10_000));
    machine
        .begin(&code, limits)
        .map_err(|error| format!("refused: {error:?}"))?;
    loop {
        match machine.next_stop(limits).map_err(|error| format!("{error:?}"))? {
            Stop::Request(_) => {
                // Bound entries ignore the dispatched host value.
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn calls(language: Language) -> usize {
        match language {
            // One serial test owns every C invocation in this executable.
            Language::C => unsafe { linked_c_calls() },
            Language::Rust => rust_provider::calls(),
        }
    }

    #[test]
    fn linked_pairing_controls_and_actual_calls() {
        let saved = include_bytes!("../api.fipi");
        for language in [Language::C, Language::Rust] {
            let descriptor = language.descriptor();
            let before = calls(language);
            assert!(paired(&descriptor, "wrong.module", saved).is_err());
            let changed = [saved.as_slice(), b"## stale snapshot\n"].concat();
            assert!(paired(&descriptor, MODULE, &changed).is_err());
            assert!(paired(&descriptor, MODULE, b"\xff").is_err());
            let mut invalid = language.descriptor();
            invalid.version = 1;
            assert!(paired(&invalid, MODULE, saved).is_err());
            invalid = language.descriptor();
            invalid.size -= 1;
            assert!(paired(&invalid, MODULE, saved).is_err());
            assert_eq!(calls(language), before);

            let provider = paired(&descriptor, MODULE, saved).unwrap();
            let source = "use proof.ops\nops.integer 42";
            // An unbound member is refused before any callback.
            let denied = execute(&provider, source, &["text", "fail"]).unwrap_err();
            assert!(denied.contains("refused: MissingMember"), "{denied}");
            assert_eq!(calls(language), before);
            assert!(execute(&provider, source, &["bool"]).is_err());
            assert_eq!(calls(language), before);
            assert_eq!(execute(&provider, source, &MEMBERS).unwrap(), Value::Int(42));
            assert_eq!(
                execute(&provider, "use proof.ops\nops.text \"한\\0글\"", &MEMBERS).unwrap(),
                Value::text("한\0글")
            );
            assert_eq!(calls(language), before + 2);
            let failed = execute(&provider, "use proof.ops\nops.fail ()", &MEMBERS).unwrap_err();
            assert!(failed.contains("fault in main at 14..25"), "{failed}");
            assert!(failed.contains("provider refused"), "{failed}");
            assert_eq!(calls(language), before + 3);
        }
        let before_files = (calls(Language::C), calls(Language::Rust));
        let dir = env::temp_dir().join(format!(
            "fipe-linked-provider-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("api.fipi");
        assert!(snapshot(&path).is_err());
        fs::write(&path, b"\xff").unwrap();
        assert!(snapshot(&path).is_err());
        fs::write(&path, saved).unwrap();
        assert_eq!(snapshot(&path).unwrap(), saved);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!((calls(Language::C), calls(Language::Rust)), before_files);
    }
}
