//! The words a reader reads for a host input error.

use super::InputError;
use core::fmt;

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "host input enters a last line that is a function of one open \
             spot; ",
        )?;
        match self.spots {
            0 => f.write_str("this one is not a function"),
            spots => write!(f, "this one has {spots}"),
        }
    }
}
