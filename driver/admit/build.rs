//! The compilation cache's build id: a digest of production sources and
//! build configuration. Cache entries carry it, so an entry from
//! another source tree, compiler, target, profile, flag set or feature set
//! misses.
use fipe_base::codec::sha256;

use std::{env, fs, path::Path, process::Command};

fn files(directory: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn text(digest: &mut sha256::Sha256, bytes: &[u8]) {
    digest.update(&(bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn main() {
    let root = env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let manifest = Path::new(&root);
    let workspace = manifest.join("../..");
    let directories = [
        "base/src",
        "program/src",
        "program/hir/src",
        "program/value/src",
        "program/mir/src",
        "program/embed/src",
        "frontend/ast/src",
        "frontend/lex/src",
        "frontend/parse/src",
        "frontend/format/src",
        "frontend/semantic/src",
        "frontend/lowering/src",
        "frontend/capture/src",
        "compile/src",
        "backend/vm/src",
        "driver/check/src",
        "driver/library/src",
        "driver/session/src",
        "driver/analysis/src",
        "driver/admit/src",
        "frontend/semantic/prelude",
        "driver/library/library",
    ];
    let (root, directories) =
        if workspace.join("driver/admit/build.rs").is_file() {
            (workspace.as_path(), directories.as_slice())
        } else {
            // A packaged crate hashes its own sources and manifest.
            (manifest, ["src"].as_slice())
        };
    let mut paths = Vec::new();
    for &directory in directories {
        files(&root.join(directory), &mut paths);
        if matches!(
            directory,
            "frontend/semantic/prelude" | "driver/library/library"
        ) {
            println!(
                "cargo:rerun-if-changed={}",
                root.join(directory).display()
            );
        }
    }
    paths.push(root.join("Cargo.toml"));
    println!(
        "cargo:rerun-if-changed={}",
        root.join("Cargo.toml").display()
    );
    println!("cargo:rerun-if-changed=build.rs");
    paths.sort();
    let mut digest = sha256::Sha256::new();
    for path in &paths {
        let name = path.strip_prefix(root).unwrap_or(path);
        if name.iter().any(|part| part == "src") {
            let file = name.file_name().unwrap().as_encoded_bytes();
            // Test-named files are gated by #[cfg(test)], already part of the cache key.
            if file == b"tests.rs"
                || file.ends_with(b"_tests.rs")
                || (file.ends_with(b".rs")
                    && name.iter().any(|part| part == "tests"))
            {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
        }
        text(&mut digest, name.to_string_lossy().as_bytes());
        text(&mut digest, &fs::read(path).unwrap_or_default());
    }
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let version = Command::new(rustc)
        .arg("-vV")
        .output()
        .map(|output| output.stdout)
        .unwrap_or_default();
    text(&mut digest, &version);
    for name in ["TARGET", "PROFILE", "OPT_LEVEL", "DEBUG"] {
        text(&mut digest, env::var(name).unwrap_or_default().as_bytes());
    }
    // The configuration that changes behaviour without changing a source:
    // features, every cfg (target, debug assertions, panic, `--cfg`), the
    // rustc flags (`-C overflow-checks`, `target-cpu`) and profile
    // overrides from the environment. Cargo runs this script afresh for
    // each of them. Cargo.toml's profiles reach the id through its text.
    // ponytail: a `[profile]` table in a Cargo config file is invisible
    // here, so its `overflow-checks` alone does not change the id; hash
    // the config files if such builds ever share a store.
    let mut configuration: Vec<_> = env::vars_os()
        .filter(|(name, _)| {
            name.to_str().is_some_and(|name| {
                name == "CARGO_ENCODED_RUSTFLAGS"
                    || ["CARGO_FEATURE_", "CARGO_CFG_", "CARGO_PROFILE_"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
            })
        })
        .collect();
    configuration.sort();
    for (name, value) in configuration {
        text(&mut digest, name.as_encoded_bytes());
        text(&mut digest, value.as_encoded_bytes());
    }
    let id = sha256::hex(&digest.finish());
    println!(
        "cargo:rustc-env=FIPE_BUILD_ID={}",
        std::str::from_utf8(&id).expect("hex digits")
    );
}
