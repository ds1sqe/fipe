use super::{terminal_value, Terminal};
use crate::time::Error;
use std::io::ErrorKind;

#[test]
fn read_replies_name_each_stable_system_error() {
    for (kind, label) in [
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
    ] {
        assert_eq!(terminal_value(Terminal::Error(kind)).unwrap_err(), label);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn read_replies_name_system_errors_without_stable_identifiers() {
    for (number, label) in [
        (40, "FilesystemLoop"),
        (115, "InProgress"),
        (24, "TooManyOpenFiles"),
        (9, "Uncategorized"),
    ] {
        let kind = std::io::Error::from_raw_os_error(number).kind();
        assert_eq!(terminal_value(Terminal::Error(kind)).unwrap_err(), label);
    }
}

#[test]
fn stopped_reads_return_the_original_reason() {
    for (terminal, label) in [
        (Terminal::Abandoned, "Abandoned"),
        (Terminal::Cancelled, "Cancelled"),
        (Terminal::TimedOut, "TimedOut"),
        (Terminal::ClockFault(Error::ClockRollback), "ClockRollback"),
    ] {
        assert_eq!(terminal_value(terminal).unwrap_err(), label);
    }
}
