# fipe-host-runtime

This standard-library runtime manages native lifecycles, scoped work and
physical debt retirement. With default features disabled, it provides the
scope, control, accounting and clock engines. The `work` module for scoped
work and the `io` module for caller budgets are available only on Unix.

- `native-io` (default) adds file and stream reads, retained storage and byte views.
- `data` (default) adds the data registry and metadata requests on Unix.
- `test-support` enables fault injection and probe controls for fixtures.
