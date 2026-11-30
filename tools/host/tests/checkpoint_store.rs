//! The checkpoint generation store through its public API: commits read
//! back, accumulate and survive a reopen; taken names are never touched;
//! a read refuses a file that is not the committed one.
#![cfg(feature = "checkpoint")]
use fipe::{
    admission::{
        CheckedMachine, CheckedSession, Checkpoint, CheckpointLimits,
        Interface, Limits, ProducerLimits, Profile, ProfileLimits, RunLimits,
        TransferLimits,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};
use fipe_host::checkpoint::{CheckpointStore, StoreError};
use std::{fs, io, path::PathBuf, rc::Rc};

fn checkpoint(provider: &[u8]) -> Checkpoint {
    let interface =
        Interface::check(&Declarations::new(), &[], Limits::default()).unwrap();
    let profile: Rc<Profile<'static, (), Reply>> = Rc::new(
        Profile::new(interface, vec![], ProfileLimits::default()).unwrap(),
    );
    let mut session = CheckedSession::new(
        Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line("one = 1") else {
        panic!("no files")
    };
    let code = report.unwrap().into_executable().unwrap();
    let mut machine = CheckedMachine::new(profile, None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Unit))
    ));
    let limits = CheckpointLimits {
        transfer: TransferLimits::default(),
        file: 64 << 20,
        provider: 1 << 10,
    };
    machine.save_checkpoint(provider, limits).unwrap()
}

/// A fresh store directory under the build's test scratch directory.
fn root(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("checkpoint-store-{}-{label}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn files(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn commits_read_back_and_survive_a_reopen() {
    let root = root("roundtrip");
    let store = CheckpointStore::open(&root).unwrap();
    let (one, two) = (checkpoint(b"one"), checkpoint(b"two"));
    let first = store.commit(&one).unwrap();
    let second = store.commit(&two).unwrap();
    assert!(first.cleanup().is_none() && second.cleanup().is_none());
    assert_eq!(files(&root), ["gen-1.fipec", "gen-2.fipec"]);
    let len = one.bytes().len();
    assert_eq!(store.read(&first, len).unwrap(), one.bytes());
    assert_eq!(store.read(&second, len).unwrap(), two.bytes());
    assert!(matches!(
        store.read(&first, len - 1),
        Err(StoreError::Io(error, None))
            if error.kind() == io::ErrorKind::FileTooLarge
    ));
    // A reopened store never reissues a generation and keeps the old ones.
    let again = CheckpointStore::open(&root).unwrap();
    let third = again.commit(&one).unwrap();
    assert_eq!(files(&root), ["gen-1.fipec", "gen-2.fipec", "gen-3.fipec"]);
    assert_eq!(again.read(&third, len).unwrap(), one.bytes());
    assert_eq!(store.read(&first, len).unwrap(), one.bytes());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn taken_names_stay_and_a_replaced_file_is_refused() {
    let root = root("taken");
    let store = CheckpointStore::open(&root).unwrap();
    let one = checkpoint(b"one");
    for n in 1..17 {
        fs::write(root.join(format!("gen-{n}.fipec")), "x").unwrap();
    }
    assert!(matches!(store.commit(&one), Err(StoreError::Collision)));
    assert_eq!(files(&root).len(), 16);
    let committed = store.commit(&one).unwrap();
    for n in 1..17 {
        assert_eq!(
            fs::read(root.join(format!("gen-{n}.fipec"))).unwrap(),
            b"x"
        );
    }
    // The same bytes under a new inode are not the committed file.
    let path = root.join("gen-17.fipec");
    assert_eq!(fs::read(&path).unwrap(), one.bytes());
    fs::remove_file(&path).unwrap();
    fs::write(&path, one.bytes()).unwrap();
    assert!(matches!(
        store.read(&committed, usize::MAX),
        Err(StoreError::Io(error, None))
            if error.kind() == io::ErrorKind::InvalidData
    ));
    fs::remove_dir_all(&root).unwrap();
}
