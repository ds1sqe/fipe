//! The runtime archive, scratch files and golden listings of the
//! tests; each test binary uses a part.
#![allow(dead_code)]
mod runtime;
pub use runtime::runtime;

use fipe_codegen_x64_elf::{elf, link, lower};
use fipe_mir::mir;
use fipe_native::codec::{self, NativeInput, Recorded, Unit};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

/// A fresh scratch directory `name` under the tests' target directory.
pub fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(env!("CARGO_TARGET_TMPDIR")).unwrap();
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}-{serial}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            }
            Err(error) => panic!("create scratch {}: {error}", dir.display()),
        }
    }
}

/// The executable of a unit, linked against the runtime: its object
/// from this backend, or from the LLVM backend (`backend/codegen-llvm`) when
/// `FIPE_BACKEND=llvm`, which runs every equivalence test on it.
pub fn executable(
    name: &str,
    unit: &Unit,
    input: &impl NativeInput,
) -> PathBuf {
    let dir = scratch(name);
    let path = dir.join(format!("{name}.o"));
    let llvm = std::env::var("FIPE_BACKEND").as_deref() == Ok("llvm");
    let bytes = unit.encode();
    if llvm {
        let ir = input
            .with_native_transport(|program| {
                fipe_codegen_llvm::module(program, &bytes)
            })
            .unwrap();
        fipe_codegen_llvm::compile(&ir, &path).unwrap();
    } else {
        let object = input
            .with_native_transport(|program| lower::object(program, &bytes))
            .unwrap();
        std::fs::write(&path, elf::write(&object).unwrap()).unwrap();
    }
    let executable = dir.join(name);
    link::link(&path, runtime(), &executable).unwrap();
    executable
}

/// Raw MIR with resources must receive the same refusal at each native entry.
pub fn assert_native_emitters_refuse(program: &mir::Program, expected: &str) {
    assert_eq!(
        program.with_native_transport(lower::lower).unwrap_err(),
        expected
    );
    assert_eq!(
        program
            .with_native_transport(|p| lower::object(p, b""))
            .unwrap_err(),
        expected
    );
    assert_eq!(
        program.with_native_transport(lower::listing).unwrap_err(),
        expected
    );
}

/// The bytes `fipe-native build` carries for a unit: its encoding and
/// the cache entries of its check.
pub fn carried(
    main: &str,
    host: Vec<(String, String)>,
    files: Vec<(String, String)>,
) -> Vec<u8> {
    let recorded = Recorded::default();
    let (unit, _) = Unit::new_cached(main, host, files, &recorded).unwrap();
    let legacy = codec::SourceProfile::Legacy;
    codec::embedded(&unit.encode(), legacy, recorded)
}

/// Runs `program` and returns its exit code.
pub fn run(program: &Path) -> i32 {
    Command::new(program).status().unwrap().code().unwrap()
}

/// `listing` equals `tests/golden/<name>.lst`; `FIPE_BLESS=1` rewrites
/// the file instead.
pub fn golden(name: &str, listing: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.lst"));
    if std::env::var_os("FIPE_BLESS").is_some() {
        std::fs::write(&path, listing).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), listing);
}
