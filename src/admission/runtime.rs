//! Guarded execution error and locator boundary. No executable indexes are permits.
use super::{Error, RunBound};
use crate::token::Span;

/// Bounded original-source coordinates, without copied source or value dumps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locator {
    pub body: Option<usize>,
    pub block: Option<usize>,
    pub node: Option<usize>,
    pub source: Option<usize>,
    pub member: Option<usize>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareError {
    InvalidDeclarations(Error),
    InvalidState,
    InvalidTicket,
    InvalidSource { site: Span },
    LimitExceeded { bound: RunBound },
    RevisionExhausted,
}

/// Admission refusals precede effects and remain distinct from runtime Fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    MissingProducer,
    StaleContext { at: Locator },
    InvalidContract { at: Locator },
    InvalidReference { at: Locator },
    InputArity { spots: usize },
    InputMismatch { at: Locator },
    InvalidInputReference { at: Locator },
    MissingMember { required: usize, at: Locator },
    IncompatibleInterface { required: usize, at: Locator },
    MissingIntrinsic { declaration: usize, at: Locator },
    IncompatibleIntrinsic { declaration: usize, at: Locator },
    UnsupportedTransport { required: usize, at: Locator },
    InvalidProfile { selector: usize },
    DuplicateEntry { selector: usize },
    InvalidCall,
    AlreadyDispatched,
    InvalidReply,
    InvalidWithdrawal,
    LimitExceeded { bound: RunBound, at: Locator },
}
impl From<RunBound> for RunError {
    fn from(bound: RunBound) -> Self {
        Self::LimitExceeded {
            bound,
            at: Locator::default(),
        }
    }
}

use super::{producer::{Catalog, Executable}, profile::Profile, RunMeter};
use alloc::{rc::Rc, vec::Vec};

/// Original VM state and the authentic owners of its installed body map.
/// This remains private until every checked event route is connected.
pub(crate) struct CheckedMachine<'binding, H, R> {
    machine: crate::vm::Machine,
    profile: Rc<Profile<'binding, H, R>>,
    installed: Option<Installed>,
}
struct Installed {
    code: Executable,
    catalog: Rc<Catalog>,
    bodies: Vec<Rc<Catalog>>,
}
impl<'binding, H, R> CheckedMachine<'binding, H, R> {
    pub(crate) fn new(profile: Rc<Profile<'binding, H, R>>, fuel: Option<u64>) -> Self {
        Self {machine: crate::vm::Machine::new(fuel), profile, installed: None}
    }

    /// Authenticate source and index reuse before the original scratch join.
    /// Graph/profile/event proof must still accept before this plan is installed.
    fn prepare_code(&self, code: &Executable, meter: Rc<RunMeter>)
        -> Result<crate::vm::admission::PreparedProgram, RunError> {
        let code = code.in_latest(Rc::clone(&meter))?;
        meter.work(1)?;
        let kept = self.installed.as_ref().filter(|installed|
            Rc::ptr_eq(&installed.code.0.owner, &code.0.owner));
        if let Some(installed) = kept {
            let program = self.machine.program().ok_or(RunError::StaleContext {at: Locator::default()})?;
            validate_join_keys(program, &code.0.program, &installed.catalog, &code.0.catalog, &meter)?;
        }
        crate::vm::admission::prepare_program(&self.machine, &code,
            kept.map_or(&[], |installed| installed.bodies.as_slice()),
            kept.map(|installed| &installed.catalog), kept.is_none(), meter)
    }
}

/// Original Joining deduplicates only overlapping populated indexed entries.
/// Authenticate those identities before it can reuse their physical body map.
fn validate_join_keys(
    kept: &crate::mir::Program,
    incoming: &crate::mir::Program,
    origin: &Catalog,
    target: &Catalog,
    meter: &RunMeter,
) -> Result<(), RunError> {
    use super::producer::Space;
    for (space, old, new) in [
        (Space::Definition, kept.definitions.as_slice(), incoming.definitions.as_slice()),
        (Space::Definition, kept.globals.as_slice(), incoming.globals.as_slice()),
        (Space::Test, kept.tests.as_slice(), incoming.tests.as_slice()),
    ] {
        for (index, (old, new)) in old.iter().zip(new).enumerate() {
            meter.work(1)?;
            if let (Some(old), Some(new)) = (old, new) {
                if *old >= kept.bodies.len() || *new >= incoming.bodies.len() {
                    return Err(RunError::InvalidReference {at: Locator::default()});
                }
                let original = origin.generations.get(space, index);
                if original.is_none() || original != target.generations.get(space, index) {
                    return Err(RunError::StaleContext {at: Locator::default()});
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod authority_tests {
    use super::*;
    use crate::{admission::{producer::{CheckedReport, CheckedSession}, Limits, ProducerLimits, ProfileLimits, RunLimits}, embed::Outcome, value::Value};

    fn source() -> CheckedSession {
        CheckedSession::new(crate::decl::Declarations::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap()
    }
    fn checked(source: &mut CheckedSession, text: &str) -> CheckedReport {
        let Outcome::Done(report) = source.line(text) else {panic!("original source publication");};
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        report
    }
    fn meter() -> Rc<RunMeter> {Rc::new(RunMeter::new(RunLimits::default()))}

    #[test]
    fn authentic_runtime_owner_checks_join_keys_before_body_reuse() {
        let mut producer = source();
        let first = checked(&mut producer, "f: Integer -> Integer = value => value\n(f, ())");
        let code = first.executable().unwrap();
        let profile = Rc::new(Profile::new((*code.0.catalog.interface).clone(),
            Vec::<super::super::profile::Entry<'_, (), ()>>::new(), ProfileLimits::default()).unwrap());
        let mut machine = CheckedMachine::new(profile, None);
        let prepared = machine.prepare_code(code, meter()).unwrap();
        let f = prepared.program().tables.borrow().definitions.iter()
            .position(|definition| definition.label == "f").unwrap();
        let old_body = prepared.program().definitions[f].unwrap();
        let ready = prepared.finish(&[], meter()).unwrap();
        let (program, bodies, code) = ready.install(&mut machine.machine);
        machine.installed = Some(Installed {catalog: Rc::clone(&code.0.catalog), bodies, code});
        assert!(matches!(crate::vm::admission::run_installed(&mut machine.machine), Outcome::Done(Ok(Value::Tuple(_)))));
        let second = checked(&mut producer, "g: Integer -> Integer = value => value\n(f, g, ())");
        let prepared = machine.prepare_code(second.executable().unwrap(), meter()).unwrap();
        assert_eq!(prepared.program().definitions[f], Some(old_body));
        assert!(Rc::ptr_eq(&prepared.owners()[old_body], &machine.installed.as_ref().unwrap().bodies[old_body]));
        let g = prepared.program().tables.borrow().definitions.iter()
            .position(|definition| definition.label == "g").unwrap();
        let ready = prepared.finish(&[], meter()).unwrap();
        let (_new_program, bodies, code) = ready.install(&mut machine.machine);
        machine.installed = Some(Installed {catalog: Rc::clone(&code.0.catalog), bodies, code});
        assert!(matches!(crate::vm::admission::run_installed(&mut machine.machine), Outcome::Done(Ok(Value::Tuple(_)))));
        let accepted = second.accepted().unwrap().clone();
        let withdrawal = producer.withdraw(&accepted).unwrap().unwrap();
        let replaced = checked(&mut producer, "g: Integer -> Integer = value => 7\n(f, g, ())");
        assert_ne!(withdrawal.catalog.generations.get(super::super::producer::Space::Definition, g),
            machine.installed.as_ref().unwrap().catalog.generations.get(super::super::producer::Space::Definition, g));
        let before = machine.machine.program().unwrap() as *const crate::mir::Program;
        let fuel = machine.machine.charged();
        assert!(matches!(machine.prepare_code(replaced.executable().unwrap(), meter()), Err(RunError::StaleContext {..})),
            "source withdrawal alone cannot authorize live indexed body reuse");
        assert_eq!(machine.machine.program().unwrap() as *const _, before);
        assert_eq!(machine.machine.charged(), fuel);
        let mut other = source();
        let foreign = checked(&mut other, "f: Integer -> Integer = value => 7\n(f, ())");
        let prepared = machine.prepare_code(foreign.executable().unwrap(), meter()).unwrap();
        assert!(prepared.owners().iter().all(|owner| Rc::ptr_eq(owner, &foreign.executable().unwrap().0.catalog)),
            "foreign producer preparation is fresh rather than an index correspondence");
        assert_eq!(machine.machine.program().unwrap() as *const _, before);
        assert_eq!(machine.machine.charged(), fuel);
        drop(program);
    }
}
