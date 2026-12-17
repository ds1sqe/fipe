use crate::run::{bound, not_admitted, Refusal, RunInternals};
use crate::{load_checked, HostRun, PrepareProfile};
use fipe_admit::admit::{self, Limits, RunError};
use fipe_host::{Host, Policy, SourceProfile};
use fipe_host_contract::CheckedDeclarations;
use fipe_semantic::decl::Declarations;
use std::path::Path;
use std::{io, rc::Rc};

#[test]
fn a_refusal_without_a_span_gives_only_run_context() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples/hello.fipe");
    let script = load_checked(&path).unwrap();
    assert_eq!(
        not_admitted(&script, &RunError::InvalidCall),
        format!(
            "the run is not admitted for {}: error[ADM022] \
             admission.invalid-call: the machine cannot accept this \
             operation in its current state\n",
            path.display()
        )
    );
}

#[test]
fn an_output_refusal_names_the_last_line_and_keeps_pending_output() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples");
    let script = load_checked(&dir.join("hello.fipe")).unwrap();
    let mut host = Host::new(Policy::none());
    host.sink.success.extend(b"pending");
    let reason = Refusal::Output("cannot write output: first\nsecond".into());
    let (result, status) = host.refuse_checked(&script, reason.clone());
    let refused = result.unwrap_err();
    let (line, column) = script.last_line;
    assert_eq!(status, 2);
    assert_eq!(refused.refusal, reason);
    assert_eq!(
        refused.error,
        format!(
        "fault in main at {line}:{column}: error[HST005] host.output: host: \
         cannot write output: first\\nsecond\n"
    )
        .as_bytes()
    );
    assert_eq!(host.sink.success, b"pending");
}

#[test]
fn an_internal_value_refusal_keeps_its_program_proof_wording() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples");
    let script = load_checked(&dir.join("hello.fipe")).unwrap();
    let mut host = Host::new(Policy::new(&dir, &[]).unwrap());
    let error = RunError::ValueProof {
        at: admit::Locator::default(),
    };
    let (result, exit) =
        host.refuse_checked(&script, Refusal::Admission(error));
    let refused = result.unwrap_err();
    assert_eq!(exit, 2);
    let words = String::from_utf8(refused.error).unwrap();
    assert_eq!(
        words,
        format!(
            "the run is not admitted for {}: error[ADM013] \
             admission.value-proof: admission cannot prove an internal \
             value's type or provenance\n",
            script.path.display()
        )
    );
}

#[test]
fn checked_runs_on_one_host_share_one_profile() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples");
    let script = load_checked(&dir.join("hello.fipe")).unwrap();
    let mut host = Host::new(Policy::new(&dir, &[]).unwrap());
    let cell = &host.offers_by_source[SourceProfile::Legacy as usize];
    assert!(cell.get().is_none());
    let (first, exit) = host.run(&script, &mut io::empty(), None);
    assert_eq!(exit, 0);
    let cell = &host.offers_by_source[SourceProfile::Legacy as usize];
    let built = Rc::clone(cell.get().unwrap());
    let (second, again) = host.run(&script, &mut io::empty(), None);
    assert_eq!(again, 0);
    let cell = &host.offers_by_source[SourceProfile::Legacy as usize];
    assert!(Rc::ptr_eq(&built, cell.get().unwrap()));
    assert!(host.offers_by_source[1..]
        .iter()
        .all(|cell| cell.get().is_none()));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.success, second.success);
    assert_eq!(first.success, b"12\n");
}

#[test]
fn an_interface_that_does_not_bind_is_checked_again_cold() {
    // Model a forged cache entry that `Offers::new` would refuse.
    // The binder accepts only the freshly checked declarations.
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub good: Integer -> Integer")
        .unwrap();
    let forged =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let cold = SourceProfile::Standard.checked_declarations(None);
    let members = cold.members().len();
    let bind = |checked_declarations: CheckedDeclarations| {
        if checked_declarations.members().len() == members {
            Host::offers(checked_declarations)
        } else {
            Err(RunError::InvalidProfile { selector: 0 })
        }
    };
    let rebuilt = std::cell::Cell::new(0);
    let cold = || {
        rebuilt.set(rebuilt.get() + 1);
        SourceProfile::Standard.checked_declarations(None)
    };
    bound(bind, forged, cold);
    assert_eq!(rebuilt.get(), 1);
    // Keep cached declarations when the handler table accepts them.
    bound(
        bind,
        SourceProfile::Standard.checked_declarations(None),
        cold,
    );
    assert_eq!(rebuilt.get(), 1);
}

#[test]
fn admission_shows_the_entry_path_as_one_field() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation/examples/hello.fipe");
    let mut script = load_checked(&path).unwrap();
    let name = "café a\tb\nc\r\u{85}\u{2028}\u{2029}.fipe";
    script.path = name.into();
    assert_eq!(
        not_admitted(&script, &RunError::InvalidCall),
        "the run is not admitted for café a\\tb\\nc\\r\\u{85}\\u{2028}\\u{2029}.fipe: \
         error[ADM022] admission.invalid-call: the machine cannot accept this \
         operation in its current state\n"
    );
    assert_eq!(script.path, Path::new(name));
}
