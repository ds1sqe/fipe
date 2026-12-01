#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The language repository holding the corpus: `FIPE_ROOT`, else the
/// checkout this package sits in.
pub fn root() -> PathBuf {
    std::env::var_os("FIPE_ROOT").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        PathBuf::from,
    )
}

pub fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|e| e == "fipe") {
            out.push(path);
        }
    }
}
