//! A new file with a unique name beside a destination, for a write that
//! ends in a rename.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Why no temporary file came out of [`create`].
pub enum Failure {
    /// The system refused to create a file in the directory.
    Create(io::Error),
    /// All 32 names tried were in use.
    Names,
}

/// Create `parent/.fipe-{tag}-{process}-{index}-{attempt}.tmp`, trying 32
/// attempts and leaving every existing entry alone.
pub fn create(
    parent: &Path,
    tag: &str,
    index: usize,
) -> Result<(PathBuf, File), Failure> {
    for attempt in 0..32 {
        let temporary = parent.join(format!(
            ".fipe-{tag}-{}-{index}-{attempt}.tmp",
            std::process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Failure::Create(error)),
        }
    }
    Err(Failure::Names)
}
