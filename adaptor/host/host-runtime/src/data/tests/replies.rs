use crate::data::{
    charge, DataError, DataLimits, Dimension, Ledger, Limits, MetadataError,
};
use crate::work::Refusal;
use fipe_io::AccountingError;

#[test]
fn metadata_replies_return_the_inner_data_label() {
    for (error, label) in [
        (DataError::Profile, "Profile"),
        (DataError::Context, "Context"),
        (DataError::Type, "Type"),
        (DataError::Issuer, "Issuer"),
        (DataError::Key, "Key"),
        (DataError::Generation, "Generation"),
        (DataError::Name, "Name"),
        (DataError::Denied, "Denied"),
        (DataError::Closed, "Closed"),
        (DataError::Busy, "Busy"),
        (DataError::Stale, "Stale"),
        (DataError::Bounds, "Bounds"),
        (DataError::DType, "DType"),
        (DataError::Device, "Device"),
        (DataError::Alignment, "Alignment"),
        (DataError::Unsupported, "Unsupported"),
        (DataError::Overflow, "Overflow"),
        (DataError::Exhausted, "Exhausted"),
        (DataError::Failed, "Failed"),
        (DataError::Budget(Dimension::CopyBytes), "Budget(CopyBytes)"),
    ] {
        assert_eq!(error.label(), label);
        assert_eq!(MetadataError::from(error).label(), label);
    }
    for (error, label) in [
        (MetadataError::Association, "Association"),
        (MetadataError::AlreadyTaken, "AlreadyTaken"),
        (MetadataError::Unknown, "Unknown"),
        (MetadataError::Unavailable, "Unavailable"),
        (MetadataError::Cancelled, "Cancelled"),
    ] {
        assert_eq!(error.label(), label);
    }
}

#[test]
fn data_and_work_keep_the_accounting_error_and_dimension() {
    let book = Ledger::new(Limits::default());
    for dimension in [
        Dimension::Tasks,
        Dimension::PhysicalJobs,
        Dimension::Backings,
        Dimension::BackingBytes,
        Dimension::Views,
        Dimension::CopyBytes,
        Dimension::InputBytes,
        Dimension::OutputBytes,
        Dimension::HandoffBytes,
        Dimension::DeliveryBytes,
        Dimension::CopiedBytes,
        Dimension::InFlightBytes,
        Dimension::NativeWrittenBytes,
        Dimension::Requests,
    ] {
        let error = AccountingError::Budget(dimension);
        let data = charge(&book, &[(dimension, u64::MAX)]).err().unwrap();
        assert_eq!(data, DataError::Budget(dimension));
        assert_eq!(Refusal::from(error), Refusal::Budget(dimension));
        assert_eq!(data.label(), error.label());
        assert_eq!(MetadataError::from(data).label(), error.label());
    }
    let amounts = [(Dimension::Views, u64::MAX), (Dimension::Views, 1)];
    assert_eq!(charge(&book, &amounts).err(), Some(DataError::Exhausted));
    assert_eq!(
        Refusal::from(AccountingError::Exhausted),
        Refusal::Exhausted
    );
}

#[test]
fn unrelated_dimensions_give_a_data_profile_error() {
    for dimension in [
        Dimension::Tasks,
        Dimension::PhysicalJobs,
        Dimension::InputBytes,
        Dimension::OutputBytes,
        Dimension::HandoffBytes,
        Dimension::DeliveryBytes,
        Dimension::InFlightBytes,
        Dimension::NativeWrittenBytes,
        Dimension::Requests,
    ] {
        assert_eq!(
            DataLimits::default().with(dimension, 0).err(),
            Some(DataError::Profile),
        );
    }
}
