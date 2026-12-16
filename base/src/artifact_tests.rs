use super::{art, ArtifactError, Kind};
use alloc::format;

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
    assert_eq!(cases.len(), art::ALL.len());
    for ((error, kind), &entry) in cases.into_iter().zip(art::ALL) {
        assert_eq!(error.entry(), entry);
        assert_eq!(error.kind(), kind);
        assert_eq!(
            format!("{}", error.diagnostic()),
            format!("error[{}] {}: {error}", entry.id, entry.code)
        );
    }
}
