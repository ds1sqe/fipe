# fipe-host-runtime

This standard-library runtime manages native lifecycles and physical debt
retirement and, with the `runner` feature, scoped work. With default features
disabled, it provides the control, accounting and clock engines. The `work`
module, which holds scopes with `runner`, and the `io` module for caller
budgets are available only on Unix.

The runtime uses `fipe-io` for I/O and the pipeline crates `fipe-base`,
`fipe-embed` and `fipe-value`. Each facet and `runner` add
`fipe-host-contract` for checked declarations, offers and standard
declarations; only `runner` adds the pipeline crates for preparing and
running checked work.

- `native-io` (default) adds file and stream reads, retained storage and byte views.
- `data` (default) adds the data registry and metadata requests on Unix.
- `test-support` enables fault injection and probe controls for fixtures.
- `runner` (off by default) adds the checked work runner on Unix: `Context`,
  `Scope`, `Host::scope` and execution routing.

Code that names a runner item selects the feature:

```toml
fipe-host-runtime = { version = "=0.2.6-dev", features = ["runner"] }
```
