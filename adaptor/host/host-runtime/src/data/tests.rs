// Short names track records, data sources, fields, Contexts and Hosts. Each
// test keeps one complete protocol scenario and its assertions together.
#![allow(clippy::many_single_char_names)]
#![expect(
    clippy::too_many_lines,
    reason = "each test keeps one complete protocol scenario and its assertions together"
)]

mod admission_limits;
mod field_access;
mod replies;
mod support;
mod worker_coordination;
