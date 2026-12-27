# fipe-host-runtime

This standard-library runtime manages native lifecycles and physical debt
retirement and, with the `runner` feature, scoped work. With default features
disabled, it provides the control, accounting and clock engines, the `work`
module, which holds scopes with `runner`, and the `io` module for caller
budgets.

The two default features are Unix only. For Windows, set
`default-features = false`; with `native-io` or `data` on, the crate stops
there with a compile error that names them.

The runtime uses `fipe-io` for I/O and the pipeline crates `fipe-base`,
`fipe-embed` and `fipe-value`. Each facet and `runner` add
`fipe-host-contract` for checked declarations, offers and standard
declarations; only `runner` adds the pipeline crates for preparing and
running checked work.

- `native-io` (default) adds file and stream reads, retained storage and byte views.
- `data` (default) adds the data registry and metadata requests.
- `test-support` enables fault injection and probe controls for fixtures.
- `runner` (off by default) adds the checked work runner: `Context`, `Scope`,
  `Host::scope` and execution routing.

Code that names a runner item selects the feature:

```toml
fipe-host-runtime = { version = "=0.2.8-dev", features = ["runner"] }
```
