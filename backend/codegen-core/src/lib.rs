//! Operand layout and temporary files for the Fipe code generators.
#![forbid(unsafe_code)]

pub mod operands;

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Temporary {
    path: PathBuf,
    // Keep the shorter path usable through both removals in Drop.
    #[cfg(target_os = "linux")]
    parent: Option<fs::File>,
}

impl AsRef<Path> for Temporary {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        self.path.pop();
        let _ = fs::remove_dir(&self.path);
    }
}

/// Reserve an absolute path for a temporary file.
///
/// The new directory goes under the parent of `output`. If its path or
/// the path inside it is too long, try [`std::env::temp_dir`]. If that
/// also fails, Linux can name the open output parent through `/proc`.
/// Keep the stem the tools record unless the file name alone is too
/// long or would be `.` or `..`. In those cases the stem is `x`.
/// Dropping the returned value removes the file and its private directory.
///
/// # Errors
///
/// When `output` has no file name, the extension cannot form a file name,
/// the parent is missing or the temporary path cannot be prepared.
///
/// ```
/// let output = std::env::temp_dir().join("program");
/// let object = fipe_codegen_core::temporary(&output, "o")?;
/// let path = object.as_ref().to_owned();
/// assert!(path.is_absolute());
/// assert_eq!(path.file_name().unwrap(), "program.o");
/// assert_ne!(path, output.with_extension("o"));
/// std::fs::write(&path, b"object")?;
/// drop(object);
/// assert!(!path.exists());
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn temporary(
    output: &Path,
    extension: &str,
) -> io::Result<impl AsRef<Path>> {
    let name = output.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    if extension.contains(std::path::is_separator) || extension.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a temporary file extension cannot contain a separator or NUL",
        ));
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // A caller may change directory before dropping the file.
    let absolute = std::path::absolute(parent)?;
    match reserve(&absolute, name, extension) {
        Err(error) if error.kind() == io::ErrorKind::InvalidFilename => {
            // A length error can precede even the lookup of the parent.
            parent.join(".").metadata()?;
            let alternate = std::path::absolute(std::env::temp_dir())
                .and_then(|dir| reserve(&dir, name, extension));
            #[cfg(target_os = "linux")]
            if alternate.is_err() {
                return through_parent(parent, name, extension);
            }
            alternate
        }
        result => result,
    }
}

#[cfg(target_os = "linux")]
fn through_parent(
    parent: &Path,
    name: &OsStr,
    extension: &str,
) -> io::Result<Temporary> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};

    // Linux O_PATH lets a caller use a directory it cannot list.
    #[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
    const O_PATH: i32 = 0x100_0000;
    #[cfg(not(any(target_arch = "sparc", target_arch = "sparc64")))]
    const O_PATH: i32 = 1 << 21;
    let handle = fs::File::options()
        .read(true)
        .custom_flags(O_PATH)
        .open(parent)?;
    // The compiler and linker must resolve the same directory as we do.
    let short = PathBuf::from(format!(
        "/proc/{}/fd/{}",
        std::process::id(),
        handle.as_raw_fd()
    ));
    let mut file = reserve(&short, name, extension)?;
    file.parent = Some(handle);
    Ok(file)
}

fn reserve(
    parent: &Path,
    name: &OsStr,
    extension: &str,
) -> io::Result<Temporary> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    loop {
        let directory = parent.join(format!(
            ".fipe-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if directory.file_name() == Some(name) {
            continue;
        }
        match builder.create(&directory) {
            Ok(()) => {
                let file = file_in(&directory, name, extension);
                if file.is_err() {
                    fs::remove_dir(directory)?;
                }
                return file;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

fn file_in(
    directory: &Path,
    name: &OsStr,
    extension: &str,
) -> io::Result<Temporary> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The process mask may have removed the owner's write bit.
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }

    // Set the extension in place. Trimming '..answer' first leaves '..'.
    let mut file = PathBuf::from(name);
    file.set_extension(extension);
    if file.file_name().is_some() {
        if let Some(path) = vacant(directory, &file)? {
            return Ok(path);
        }
    }
    let short = Path::new("x").with_extension(extension);
    vacant(directory, &short)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "temporary file extension is too long",
        )
    })
}

// None means that the file name itself is too long. A long path needs
// a shorter directory first, even when the directory number just grew.
fn vacant(directory: &Path, file: &Path) -> io::Result<Option<Temporary>> {
    let path = directory.join(file);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(Some(Temporary {
                path,
                #[cfg(target_os = "linux")]
                parent: None,
            }))
        }
        Err(error)
            if error.kind() == io::ErrorKind::InvalidFilename
                && name_too_long(&path, file) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
    }
}

#[cfg(target_os = "linux")]
fn name_too_long(path: &Path, file: &Path) -> bool {
    // Linux counts the trailing NUL in PATH_MAX. Below that limit the
    // file system has already told us the name alone does not fit.
    const PATH_MAX: usize = 4096;
    path.as_os_str().len() < PATH_MAX || file.as_os_str().len() >= PATH_MAX
}

#[cfg(not(target_os = "linux"))]
fn name_too_long(path: &Path, file: &Path) -> bool {
    // Try the directory at the same length without a long component.
    let mut padded = path.parent().unwrap().as_os_str().to_owned();
    padded
        .push(std::path::MAIN_SEPARATOR_STR.repeat(file.as_os_str().len() + 1));
    fs::metadata(padded).is_ok()
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
