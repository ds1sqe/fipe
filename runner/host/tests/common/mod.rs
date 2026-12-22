#![allow(dead_code)]

use fipe_host::{Host, Policy};
use std::{
    cell::RefCell,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, SystemTime},
};

pub mod measure;

pub fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// `rm-old` reads each entry's age, as the dogfood test dates it.
pub fn date_stale(dir: &Path) {
    let year = Duration::from_hours(365 * 24);
    let old = SystemTime::UNIX_EPOCH + 31 * year;
    let new = SystemTime::now() + 20 * year;
    for (file, time) in [
        ("old.log", old),
        ("cache/older.tmp", old),
        ("keep.txt", new),
        ("cache/newer.tmp", new),
    ] {
        let file = fs::OpenOptions::new()
            .write(true)
            .open(dir.join("input/stale").join(file))
            .unwrap();
        file.set_modified(time).unwrap();
    }
}

/// Every file under `dir` by relative path, with its bytes.
pub fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, kept: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, kept);
            } else {
                let bytes = fs::read(&path).unwrap();
                kept.push((path.strip_prefix(root).unwrap().into(), bytes));
            }
        }
    }
    let mut kept = Vec::new();
    walk(dir, dir, &mut kept);
    kept.sort();
    kept
}

pub fn host(dir: &Path, args: &[&str]) -> Host {
    Host::new(Policy::new(dir, &[]).unwrap())
        .with_args(args.iter().map(|arg| String::from(*arg)).collect())
}

pub fn input(dir: &Path, file: Option<&str>) -> Vec<u8> {
    file.map_or_else(Vec::new, |file| fs::read(dir.join(file)).unwrap())
}

pub struct Temp(pub PathBuf);

impl Temp {
    pub fn path(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A writer every clone shares, to read back what a stream received.
#[derive(Clone, Default)]
pub struct Shared(pub Rc<RefCell<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
