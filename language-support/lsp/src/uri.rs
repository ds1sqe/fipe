//! `file:` URIs and paths.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use lsp_types::Uri;

fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut iter = text.bytes();
    while let Some(byte) = iter.next() {
        if byte == b'%' {
            let hex = [iter.next()?, iter.next()?];
            bytes.push(
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?,
            );
        } else {
            bytes.push(byte);
        }
    }
    let decoded = String::from_utf8(bytes).ok()?;
    (!decoded.contains('\0')).then_some(decoded)
}

fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// The absolute filesystem path a `file:` URI names.
/// Queries, fragments and unsupported authorities are not filesystem paths.
#[must_use]
pub fn path(uri: &Uri) -> Option<PathBuf> {
    if !uri.scheme()?.as_str().eq_ignore_ascii_case("file")
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return None;
    }
    let authority = uri.authority()?;
    if authority.userinfo().is_some() || authority.port().is_some() {
        return None;
    }
    let authority = decode(authority.as_str())?;
    if authority.contains(['/', '\\']) {
        return None;
    }
    let decoded = decode(uri.path().as_str())?;
    native_path(&authority, &decoded)
}

#[cfg(not(windows))]
fn native_path(authority: &str, decoded: &str) -> Option<PathBuf> {
    if (!authority.is_empty() && !authority.eq_ignore_ascii_case("localhost"))
        || !decoded.starts_with('/')
    {
        return None;
    }
    Some(PathBuf::from(decoded))
}

#[cfg(windows)]
fn native_path(authority: &str, decoded: &str) -> Option<PathBuf> {
    if authority.is_empty() || authority.eq_ignore_ascii_case("localhost") {
        let drive = decoded.strip_prefix('/')?;
        let bytes = drive.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/'
        {
            return Some(PathBuf::from(drive.replace('/', "\\")));
        }
        if authority.is_empty() {
            return None;
        }
        // A localhost authority with a share path is a local UNC share.
    }
    if authority.contains([':', '[', ']']) {
        return None;
    }
    let share = decoded.strip_prefix('/')?.split('/').next()?;
    if share.is_empty() || matches!(share, "." | "..") {
        return None;
    }
    Some(PathBuf::from(format!(
        "\\\\{authority}{}",
        decoded.replace('/', "\\")
    )))
}

#[cfg(not(windows))]
fn file_uri(path: &Path) -> Option<String> {
    path.is_absolute()
        .then(|| format!("file://{}", encode(&path.to_string_lossy())))
}

#[cfg(windows)]
fn file_uri(path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    if !path.is_absolute() {
        return None;
    }
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let text = path.to_string_lossy().replace('\\', "/");
    match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            let normal = text.strip_prefix("//?/").unwrap_or(&text);
            Some(format!(
                "file:///{}:{}",
                char::from(drive.to_ascii_uppercase()),
                encode(&normal[2..])
            ))
        }
        Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => {
            let normal = text
                .strip_prefix("//?/UNC/")
                .or_else(|| text.strip_prefix("//"))?;
            Some(format!("file://{}", encode(normal)))
        }
        _ => None,
    }
}

/// Compare selected filesystem spellings without resolving or reading the file.
/// Windows canonical paths may add a verbatim prefix absent from editor URIs.
pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(windows)]
    {
        file_uri(left)
            .zip(file_uri(right))
            .is_some_and(|(left, right)| left == right)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// An edit must name the original file, even when another file's name
/// contains the replacement character used by a lossy path conversion.
pub(crate) fn for_edit(file: &Path) -> Option<Uri> {
    file.to_str()?;
    let uri = Uri::from_str(&file_uri(file)?).ok()?;
    same_path(file, &path(&uri)?).then_some(uri)
}

/// The `file:` URI of an absolute path.
///
/// # Panics
/// If the path is relative, or is an unsupported Windows device/verbatim path.
/// Windows disk and UNC paths, including their canonical verbatim forms, work.
#[must_use]
pub fn of(path: &Path) -> Uri {
    let encoded =
        file_uri(path).expect("file URI requires an absolute disk or UNC path");
    Uri::from_str(&encoded).expect("a percent-encoded file URI")
}

#[cfg(test)]
#[path = "uri_tests.rs"]
mod tests;
