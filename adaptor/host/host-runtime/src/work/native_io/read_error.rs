//! Names returned by a checked read.
#![deny(clippy::wildcard_enum_match_arm)]

use std::io::ErrorKind;

const STABLE: &[(ErrorKind, &str)] = &[
    (ErrorKind::NotFound, "NotFound"),
    (ErrorKind::PermissionDenied, "PermissionDenied"),
    (ErrorKind::ConnectionRefused, "ConnectionRefused"),
    (ErrorKind::ConnectionReset, "ConnectionReset"),
    (ErrorKind::HostUnreachable, "HostUnreachable"),
    (ErrorKind::NetworkUnreachable, "NetworkUnreachable"),
    (ErrorKind::ConnectionAborted, "ConnectionAborted"),
    (ErrorKind::NotConnected, "NotConnected"),
    (ErrorKind::AddrInUse, "AddrInUse"),
    (ErrorKind::AddrNotAvailable, "AddrNotAvailable"),
    (ErrorKind::NetworkDown, "NetworkDown"),
    (ErrorKind::BrokenPipe, "BrokenPipe"),
    (ErrorKind::AlreadyExists, "AlreadyExists"),
    (ErrorKind::WouldBlock, "WouldBlock"),
    (ErrorKind::NotADirectory, "NotADirectory"),
    (ErrorKind::IsADirectory, "IsADirectory"),
    (ErrorKind::DirectoryNotEmpty, "DirectoryNotEmpty"),
    (ErrorKind::ReadOnlyFilesystem, "ReadOnlyFilesystem"),
    (ErrorKind::StaleNetworkFileHandle, "StaleNetworkFileHandle"),
    (ErrorKind::InvalidInput, "InvalidInput"),
    (ErrorKind::InvalidData, "InvalidData"),
    (ErrorKind::TimedOut, "TimedOut"),
    (ErrorKind::WriteZero, "WriteZero"),
    (ErrorKind::StorageFull, "StorageFull"),
    (ErrorKind::NotSeekable, "NotSeekable"),
    (ErrorKind::QuotaExceeded, "QuotaExceeded"),
    (ErrorKind::FileTooLarge, "FileTooLarge"),
    (ErrorKind::ResourceBusy, "ResourceBusy"),
    (ErrorKind::ExecutableFileBusy, "ExecutableFileBusy"),
    (ErrorKind::Deadlock, "Deadlock"),
    (ErrorKind::CrossesDevices, "CrossesDevices"),
    (ErrorKind::TooManyLinks, "TooManyLinks"),
    (ErrorKind::InvalidFilename, "InvalidFilename"),
    (ErrorKind::ArgumentListTooLong, "ArgumentListTooLong"),
    (ErrorKind::Interrupted, "Interrupted"),
    (ErrorKind::Unsupported, "Unsupported"),
    (ErrorKind::UnexpectedEof, "UnexpectedEof"),
    (ErrorKind::OutOfMemory, "OutOfMemory"),
    (ErrorKind::Other, "Other"),
];

pub(super) fn label(kind: ErrorKind) -> &'static str {
    if let Some((_, name)) = STABLE.iter().find(|(known, _)| *known == kind) {
        return name;
    }
    // Rust 1.98.1 can return these four kinds but has no stable
    // identifiers for them. Their Display text is platform independent.
    match kind.to_string().as_str() {
        "filesystem loop or indirection limit (e.g. symlink loop)" => {
            "FilesystemLoop"
        }
        "in progress" => "InProgress",
        "too many open files" => "TooManyOpenFiles",
        "uncategorized error" => "Uncategorized",
        _ => "Other",
    }
}
