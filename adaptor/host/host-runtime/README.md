# fipe-host-runtime

This standard-library runtime manages native lifecycles, scoped work and
physical debt retirement. With default features disabled, it provides the
scope, control, accounting and clock engines. The `work` module for scoped
work and the `io` module for caller budgets are available only on Unix.

The runtime uses `fipe-host-contract` for checked interfaces, profiles and
standard declarations, `fipe-io` for I/O, and pipeline crates for preparing
and running work.

- `native-io` (default) adds file and stream reads, retained storage and byte views.
- `data` (default) adds the data registry and metadata requests on Unix.
- `test-support` enables fault injection and probe controls for fixtures.
