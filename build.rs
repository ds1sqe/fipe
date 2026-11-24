//! The compilation cache's build id: a digest of everything that decides
//! what this crate compiles to. Cache entries carry it, so an entry from
//! another source tree, compiler, target, profile or feature set misses.
#[path = "src/admission/cache/sha256.rs"]
mod sha256;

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
    let root = Path::new(&root);
    let mut paths = Vec::new();
    for directory in ["src", "prelude", "library"] {
        files(&root.join(directory), &mut paths);
        println!("cargo:rerun-if-changed={directory}");
    }
    paths.push(root.join("Cargo.toml"));
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=build.rs");
    paths.sort();
    let mut digest = sha256::Sha256::new();
    for path in &paths {
        let name = path.strip_prefix(root).unwrap_or(path);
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
    let mut features: Vec<_> = env::vars()
        .filter(|(name, _)| name.starts_with("CARGO_FEATURE_"))
        .map(|(name, _)| name)
        .collect();
    features.sort();
    for name in ["TARGET", "PROFILE", "OPT_LEVEL", "DEBUG"] {
        text(&mut digest, env::var(name).unwrap_or_default().as_bytes());
    }
    for name in features {
        text(&mut digest, name.as_bytes());
    }
    let id = sha256::hex(&digest.finish());
    println!(
        "cargo:rustc-env=FIPE_BUILD_ID={}",
        std::str::from_utf8(&id).expect("hex digits")
    );
}
