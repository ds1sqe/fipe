use super::*;
#[test]
fn poisoned_native_storage_still_retires() {
    let owner = Owner::new(PathBuf::from("never-open"), Ownership::Session);
    let retirement = owner.retirement();
    assert!(std::panic::catch_unwind(|| {
        let _guard = retirement.0.lock().unwrap();
        panic!("poison native storage");
    })
    .is_err());
    drop(Buffer {
        bytes: [0; 3],
        retirement: retirement.clone(),
    });
    drop(ReadBuffer::View {
        lease: None,
        retirement: retirement.clone(),
    });
    drop(owner);
    let native = retirement
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(native.status.cleanup, Cleanup::Closed);
    assert_eq!(
        native.status.events,
        [Event::BufferRetired, Event::BufferRetired, Event::Close]
    );
}

#[test]
fn injected_spawn_refusal_retires_buffer_and_preserves_file() {
    let mut owner = Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
    owner.grant_read(true);
    let mut declarations = fipe_semantic::decl::Declarations::new();
    declarations
        .module("io", "pub type resource File\npub acquire: () -> File")
        .unwrap();
    let mut session = fipe_session::session::Session::new(declarations);
    let fipe_embed::embed::Outcome::Done(report) =
        session.line("io.acquire ()")
    else {
        panic!("checked File witness");
    };
    let witness =
        ResourceType::registered(&report.unit.unwrap().tables(), "io", "File")
            .unwrap();
    owner.open(&owner.path.clone(), witness).unwrap();
    let file = {
        let mut native = owner.native.0.lock().unwrap();
        native.status.active = true;
        native.status.events.push(Event::Start);
        native.file.take().unwrap()
    };
    let buffer = Buffer {
        bytes: [0; 3],
        retirement: owner.retirement(),
    };
    // Controlled refused-spawn path; do not exhaust host OS threads.
    owner.reject_worker_start(file, buffer, io::ErrorKind::WouldBlock);
    let status = owner.status();
    assert!(!status.active);
    assert_eq!(status.primary_error, Some(io::ErrorKind::WouldBlock));
    assert_eq!(
        status.events,
        [
            Event::Open,
            Event::Start,
            Event::BufferRetired,
            Event::StartFailed(io::ErrorKind::WouldBlock)
        ]
    );
    let alias = owner.alias().unwrap();
    assert_eq!(
        owner.begin_read(&alias).unwrap().finish().result,
        Ok(Vec::new())
    );
    owner.dispose().unwrap();
    assert_eq!(owner.status().cleanup, Cleanup::Closed);
    assert_eq!(
        owner
            .status()
            .events
            .iter()
            .filter(|event| **event == Event::Released)
            .count(),
        1
    );
}
#[test]
fn unavailable_proc_diagnostic_does_not_strand_a_real_read() {
    let mut owner = Owner::new(PathBuf::from("/dev/null"), Ownership::Session);
    owner.grant_read(true);
    owner.native.0.lock().unwrap().observe_worker(
        Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        -1,
    );
    let mut declarations = fipe_semantic::decl::Declarations::new();
    declarations
        .module("io", "pub type resource File\npub acquire: () -> File")
        .unwrap();
    let mut session = fipe_session::session::Session::new(declarations);
    let fipe_embed::embed::Outcome::Done(report) =
        session.line("io.acquire ()")
    else {
        panic!("checked File witness");
    };
    let witness =
        ResourceType::registered(&report.unit.unwrap().tables(), "io", "File")
            .unwrap();
    owner.open(&owner.path.clone(), witness).unwrap();
    let job = owner.begin_read(&owner.alias().unwrap()).unwrap();
    assert_eq!(job.finish().result, Ok(Vec::new()));
    owner.dispose().unwrap();
    let status = owner.status();
    assert!(!status.active);
    assert_eq!(status.cleanup, Cleanup::Closed);
    assert!(status.events.contains(&Event::ObservationUnavailable(
        io::ErrorKind::PermissionDenied
    )));
    assert!(status.events.contains(&Event::Released));
}
#[test]
fn owner_session_counter_refuses_exhaustion_without_effects() {
    let mut owner = Owner::new(PathBuf::from("never-open"), Ownership::Session);
    owner.session = u64::MAX;
    assert_eq!(owner.dispose(), Err(Refusal::Exhausted));
    assert_eq!(owner.status().cleanup, Cleanup::Open);
    assert!(owner.status().events.is_empty());
}
