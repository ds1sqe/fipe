use crate::admit::{AcquireError, RunError};
use fipe_base::error::adm;

#[test]
fn reader_errors_keep_their_own_entry_and_refusals_delegate() {
    const REFUSED: AcquireError<()> =
        AcquireError::Refused(RunError::InputArity { spots: 2 });
    for (error, expected) in [
        (REFUSED, &adm::INPUT_ARITY),
        (AcquireError::Refused(RunError::RunPaused), &adm::RUN_PAUSED),
        (AcquireError::Reader(()), &adm::READER),
    ] {
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
}
