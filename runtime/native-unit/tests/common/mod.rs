//! Scratch files, embedded unit bytes and the runtime archive for driver tests.
#![allow(dead_code)]

use fipe_native::codec::{self, Recorded, Unit};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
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

/// Builds the runtime archive once per test binary into the outer target
/// directory. Cargo does not hold its build lock while tests run.
pub fn runtime() -> &'static Path {
    static ARCHIVE: OnceLock<PathBuf> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .parent()
            .expect("CARGO_TARGET_TMPDIR has a parent");
        let release = !cfg!(debug_assertions);
        let status = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "--offline",
                "-p",
                "fipe-native-runtime",
            ])
            .arg("--target-dir")
            .arg(target)
            .args(release.then_some("--release"))
            .status()
            .unwrap();
        assert!(status.success(), "the runtime does not build");
        let profile = if release { "release" } else { "debug" };
        target.join(profile).join("libfipe_native_runtime.a")
    })
}
