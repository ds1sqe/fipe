use crate::run::{bound, not_admitted, Refusal, RunInternals};
use crate::{load_checked, HostRun, PrepareProfile};
use fipe_admit::admit;
use fipe_admit::admit::{Limits, RunError};
use fipe_host::{Host, Policy, SourceProfile};
use fipe_host_contract::Interface;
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
                "the run is not admitted for {}: an internal admission error (InvalidCall)\n",
                path.display()
            )
        );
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
                "the run is not admitted for {}: admission cannot prove an internal value's type or provenance\n",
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
    let cell = &host.profiles[SourceProfile::Legacy as usize];
    assert!(cell.get().is_none());
    let (first, exit) = host.run(&script, &mut io::empty(), None);
    assert_eq!(exit, 0);
    let cell = &host.profiles[SourceProfile::Legacy as usize];
    let built = Rc::clone(cell.get().unwrap());
    let (second, again) = host.run(&script, &mut io::empty(), None);
    assert_eq!(again, 0);
    let cell = &host.profiles[SourceProfile::Legacy as usize];
    assert!(Rc::ptr_eq(&built, cell.get().unwrap()));
    assert!(host.profiles[1..].iter().all(|cell| cell.get().is_none()));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.success, second.success);
    assert_eq!(first.success, b"12\n");
}

#[test]
fn an_interface_that_does_not_bind_is_checked_again_cold() {
    // A forged cached interface is refused by `Profile::new`; the
    // binder here refuses every interface but the cold one.
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub good: Integer -> Integer")
        .unwrap();
    let forged =
        Interface::check(&declarations, &[], Limits::default()).unwrap();
    let cold = SourceProfile::Standard.interface(None);
    let members = cold.members().len();
    let bind = |interface: Interface| {
        if interface.members().len() == members {
            Host::profile(interface)
        } else {
            Err(RunError::InvalidProfile { selector: 0 })
        }
    };
    let rebuilt = std::cell::Cell::new(0);
    let cold = || {
        rebuilt.set(rebuilt.get() + 1);
        SourceProfile::Standard.interface(None)
    };
    bound(bind, forged, cold);
    assert_eq!(rebuilt.get(), 1);
    // An interface that binds is kept.
    bound(bind, SourceProfile::Standard.interface(None), cold);
    assert_eq!(rebuilt.get(), 1);
}
