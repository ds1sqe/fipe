//! Linking an object against the runtime with `cc`, which finds the C
//! start files and libc that bare `ld` would need named.
//!
//! ```
//! use fipe_codegen_x64_elf::link;
//! let exe = std::env::temp_dir().join("hello");
//! let object = link::temporary(&exe, "o")?;
//! assert_eq!(object.as_ref().file_name().unwrap(), "hello.o");
//! assert_ne!(object.as_ref(), exe.with_extension("o"));
//! # Ok::<(), std::io::Error>(())
//! ```
pub use fipe_codegen_core::temporary;
use fipe_mir::{nat, Entry, Kind};
use std::{fmt, io, path::Path, process::Command};

/// The system libraries the runtime's standard library needs: rustc's
/// `--print native-static-libs` for this staticlib on x86-64 Linux,
/// checked against it by `scripts/probes.sh`.
pub const NATIVE_LIBS: &[&str] = &[
    "-lgcc_s",
    "-lutil",
    "-lrt",
    "-lpthread",
    "-lm",
    "-ldl",
    "-lc",
];

/// Why linking failed. The fields keep the original I/O error
/// or standard error text. Only its display quotes control characters.
///
/// ```
/// use fipe_codegen_x64_elf::link::Error;
/// let error = Error::Spawn(std::io::Error::other("line one\nline two"));
/// assert_eq!(error.entry().id, "NAT019");
/// assert!(error.to_string().contains("one\\nline"));
/// ```
#[derive(Debug)]
pub enum Error {
    /// Could not start `cc` or collect its result.
    Spawn(io::Error),
    /// `cc` ended unsuccessfully. Its standard error may be empty.
    Failed(String),
}

#[deny(clippy::wildcard_enum_match_arm)]
impl Error {
    /// The catalogue entry for this reason.
    ///
    /// ```
    /// use fipe_codegen_x64_elf::link::Error;
    /// let error = Error::Failed("one\ntwo".into());
    /// assert_eq!(error.entry().id, "NAT020");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Spawn(_) => &nat::CC_INVOKE,
            Self::Failed(_) => &nat::CC_STATUS,
        }
    }

    /// The kind of this diagnostic.
    ///
    /// ```
    /// use fipe_codegen_x64_elf::link::Error;
    /// use fipe_mir::Kind;
    /// let error = Error::Failed("one\ntwo".into());
    /// assert_eq!(error.kind(), Kind::Refused);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }

    /// A single labelled line without a command prefix.
    ///
    /// ```
    /// use fipe_codegen_x64_elf::link::Error;
    /// let error = Error::Failed("one\ntwo".into());
    /// assert_eq!(error.diagnostic().to_string(),
    ///     "error[NAT020] native.cc-status: cc failed: one\\ntwo");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(
                f,
                "cannot run cc or collect its result: {}",
                nat::visible(&error.to_string())
            ),
            Self::Failed(stderr) if stderr.is_empty() => {
                f.write_str("cc failed without a message on standard error")
            }
            Self::Failed(stderr) => {
                write!(f, "cc failed: {}", nat::visible(stderr))
            }
        }
    }
}

impl std::error::Error for Error {}

/// Links `object` with the runtime archive `runtime` into the
/// executable `output`.
///
/// # Errors
///
/// When `cc` cannot be started, its result is unavailable or it
/// exits unsuccessfully.
///
/// ```
/// use fipe_codegen_x64_elf::link;
/// let target = std::env::temp_dir().join("example");
/// let absent = link::temporary(&target, "o")?;
/// let path = absent.as_ref();
/// let error = link::link(path, &path.with_extension("a"), &path.with_extension("exe"))
///     .unwrap_err();
/// assert!(matches!(error.entry().id, "NAT019" | "NAT020"));
/// # Ok::<(), std::io::Error>(())
/// ```
pub fn link(object: &Path, runtime: &Path, output: &Path) -> Result<(), Error> {
    let result = Command::new("cc")
        .arg(object)
        .arg(runtime)
        .args(NATIVE_LIBS)
        .arg("-o")
        .arg(output)
        .output()
        .map_err(Error::Spawn)?;
    if result.status.success() {
        Ok(())
    } else {
        Err(Error::Failed(
            String::from_utf8_lossy(&result.stderr).into_owned(),
        ))
    }
}
