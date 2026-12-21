use super::{art, ArtifactError, Kind, PairError, WriteError};
use crate::meter::declarations::{Bound, Error as Interface};
use alloc::{format, string::ToString};

#[test]
fn reader_errors_follow_catalogue_order() {
    let cases = [
        (ArtifactError::WrongKind, Kind::Refused),
        (ArtifactError::Version, Kind::Refused),
        (ArtifactError::Encoding, Kind::Refused),
        (ArtifactError::Flags, Kind::Corrupt),
        (ArtifactError::Length { at: 16 }, Kind::Corrupt),
        (ArtifactError::Utf8 { at: 36 }, Kind::Corrupt),
        (ArtifactError::Order { at: 110 }, Kind::Corrupt),
        (ArtifactError::Reference { at: 39 }, Kind::Corrupt),
        (ArtifactError::Span { at: 130 }, Kind::Corrupt),
        (ArtifactError::Integrity, Kind::Corrupt),
        (ArtifactError::Limit { at: 32 }, Kind::Limit),
    ];
    assert_eq!(cases.len() + 11, art::ALL.len());
    for ((error, kind), &entry) in cases.into_iter().zip(art::ALL) {
        assert_eq!(error.entry(), entry);
        assert_eq!(error.kind(), kind);
        assert_eq!(
            format!("{}", error.diagnostic()),
            format!("error[{}] {}: {error}", entry.id, entry.code)
        );
    }
}

#[test]
fn writer_errors_follow_catalogue_order_after_the_reader_errors() {
    let cases = [
        (WriteError::Package, Kind::Refused),
        (WriteError::Export { index: 3 }, Kind::Refused),
        (WriteError::Unretained { export: 1 }, Kind::Refused),
        (WriteError::Lineage, Kind::Refused),
        (WriteError::Exhausted, Kind::Refused),
        (WriteError::Limit, Kind::Limit),
    ];
    assert_eq!(cases.len() + 16, art::ALL.len());
    for ((error, kind), &entry) in cases.into_iter().zip(&art::ALL[11..]) {
        assert_eq!(error.entry(), entry);
        assert_eq!(error.kind(), kind);
        assert_eq!(
            format!("{}", error.diagnostic()),
            format!("error[{}] {}: {error}", entry.id, entry.code)
        );
    }
}

#[test]
fn an_interface_error_keeps_the_entry_of_its_cause() {
    let inner = Interface::LimitExceeded { bound: Bound::Work };
    let error = WriteError::Interface(inner.clone());
    assert_eq!(error.entry(), inner.entry());
    assert_eq!(error.kind(), inner.kind());
    assert_eq!(error.to_string(), inner.to_string());
    assert_eq!(
        format!("{}", error.diagnostic()),
        format!("{}: {inner}", inner.entry().label())
    );
}

#[test]
fn pairing_errors_follow_catalogue_order_after_the_writer_errors() {
    let cases = [
        (PairError::Package, Kind::Refused),
        (PairError::Revision, Kind::Refused),
        (PairError::Source { index: 2 }, Kind::Refused),
        (PairError::Member { index: 5 }, Kind::Refused),
        (PairError::Export { index: 0 }, Kind::Refused),
    ];
    assert_eq!(cases.len() + 17, art::ALL.len());
    for ((error, kind), &entry) in cases.into_iter().zip(&art::ALL[17..]) {
        assert_eq!(error.entry(), entry);
        assert_eq!(error.kind(), kind);
        assert_eq!(
            format!("{}", error.diagnostic()),
            format!("error[{}] {}: {error}", entry.id, entry.code)
        );
    }
}

#[test]
fn a_write_error_inside_a_pairing_error_keeps_its_entry() {
    let error = PairError::Write(WriteError::Exhausted);
    assert_eq!(error.entry(), WriteError::Exhausted.entry());
    assert_eq!(error.kind(), Kind::Refused);
    assert_eq!(error.to_string(), WriteError::Exhausted.to_string());
}
