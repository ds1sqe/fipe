//! Native lifecycle ownership, scoped work and physical debt retirement.
//! With no default features, this std runtime provides the control,
//! accounting and clock engines; the off-by-default `runner` feature adds the
//! checked Context, Scope and Execution. `native-io` adds File/Stream reads,
//! retained native storage and byte views; `data` independently adds the data
//! registry and metadata requests. Both facets are enabled by default for
//! existing consumers. Application scenarios and the single-read Driver live
//! in the fixture. The off-by-default `test-support` feature exposes fixture fault/probe controls.
#![cfg_attr(
    all(feature = "native-io", not(feature = "test-support")),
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
let _ = fipe_host_runtime::Retirement::drain_failed;
```
"
)]
#![cfg_attr(
    all(unix, feature = "data", not(feature = "test-support")),
    doc = r"
These controls exist only with the `test-support` feature:

```compile_fail,E0599
let _ = fipe_host_runtime::work::Host::set_metadata_available;
```

```compile_fail,E0599
let _ = fipe_host_runtime::work::MetadataReply::universal_positive;
```

"
)]
#![cfg_attr(
    all(unix, feature = "data"),
    doc = r"
The source-declaration length probe is private to unit tests, regardless of
the `test-support` feature; declarations do not establish a runtime length.

```compile_fail,E0425
let _ = fipe_host_runtime::data::declared_length;
```
"
)]
// The refusal contracts of this proof fixture are its typed `Refusal` enums
// and the resource-lifecycle, work-completion and metadata-facts pages under
// Documentation/. Panics enforce internal call, alias, borrow and lock invariants.
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Guards are held across the whole state transition they protect; the
// suggested early drops would split those updates.
#![allow(clippy::significant_drop_tightening)]
pub mod time;

#[cfg(feature = "native-io")]
mod native_io;
#[cfg(feature = "native-io")]
pub use native_io::*;

/// Bounded, application-owned completion example.
#[cfg(unix)]
pub mod work;

pub mod buffer;

/// Caller io budgets over the shared accounting Books.
#[cfg(unix)]
pub mod io;

/// Fixed typed record and revision-bound views.
#[cfg(all(unix, feature = "data"))]
pub mod data;
