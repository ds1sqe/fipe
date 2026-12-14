# fipe-host-runner

This crate loads Fipe scripts and runs them on the [std host](../../adaptor/host/host/README.md).
Import `fipe_host_runner::HostRun` to call `run`, `run_trusted`, `dispatch`
or `with_cache` on a `fipe_host::Host`. Use `load_checked` and `run` to
prove a script before its first effect. The trusted path uses `load`
and `run_trusted`.

Import `fipe_host_runner::PrepareProfile` to prepare a library, parse its
modules or check its declarations on a `fipe_host::SourceProfile`. The
`Graph` and `File` types retain source text for tools. The `cache` module
stores checked entries under a private directory.
