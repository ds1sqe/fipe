//! Native lifecycle ownership, scoped work and physical debt retirement.
//! This optional std runtime retains accepted native storage until physical
//! return and provides the existing checked Work, Scope and metadata engines;
//! application scenarios and the fixed single-read Driver live in the fixture.
//! The off-by-default `test-support` feature exposes fixture fault/probe controls.
#![cfg_attr(
    not(feature = "test-support"),
    doc = r"
These controls exist only with the `test-support` feature:

```compile_fail,E0599
let _ = fipe_host_runtime::Owner::inject_cleanup_failure;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::inject_setup_failure;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::inject_cleanup_failure;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::set_metadata_available;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::MetadataReply::universal_positive;
```

```compile_fail,E0599
let _ = fipe_host_runtime::Retirement::drain_failed;
```
"
)]
//!
//! The source-declaration length probe is private to unit tests, regardless of
//! the `test-support` feature; declarations do not establish a runtime length.
//!
//! ```compile_fail,E0425
//! let _ = fipe_host_runtime::data::declared_length;
//! ```
// The refusal contracts of this proof fixture are its typed `Refusal` enums
// and the resource-lifecycle, work-completion and metadata-facts pages under
// Documentation/. Panics enforce internal call, alias, borrow and lock invariants.
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Guards are held across the whole state transition they protect; the
// suggested early drops would split those updates.
#![allow(clippy::significant_drop_tightening)]
pub mod time;

mod native_io;
pub use native_io::*;

/// Bounded, application-owned completion example.
#[cfg(unix)]
pub mod work;

pub mod buffer;

/// Fixed typed record and revision-bound views.
#[cfg(unix)]
pub mod data;
