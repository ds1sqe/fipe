use super::{AccountingError, Dimension};

#[test]
fn accounting_reply_names_every_budget_dimension() {
    assert_eq!(AccountingError::Exhausted.label(), "Exhausted");
    for (dimension, label) in [
        (Dimension::Tasks, "Budget(Tasks)"),
        (Dimension::PhysicalJobs, "Budget(PhysicalJobs)"),
        (Dimension::Backings, "Budget(Backings)"),
        (Dimension::BackingBytes, "Budget(BackingBytes)"),
        (Dimension::Views, "Budget(Views)"),
        (Dimension::CopyBytes, "Budget(CopyBytes)"),
        (Dimension::InputBytes, "Budget(InputBytes)"),
        (Dimension::OutputBytes, "Budget(OutputBytes)"),
        (Dimension::HandoffBytes, "Budget(HandoffBytes)"),
        (Dimension::DeliveryBytes, "Budget(DeliveryBytes)"),
        (Dimension::CopiedBytes, "Budget(CopiedBytes)"),
        (Dimension::InFlightBytes, "Budget(InFlightBytes)"),
        (Dimension::NativeWrittenBytes, "Budget(NativeWrittenBytes)"),
        (Dimension::Requests, "Budget(Requests)"),
    ] {
        assert_eq!(AccountingError::Budget(dimension).label(), label);
    }
}
