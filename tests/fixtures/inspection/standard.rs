//! Run the same checked probe that the clients inspect against the CLI's host.
use fipe_host_runner::{load_checked, HostRun};
use std::{fs, path::Path};

pub fn controls(dir: &Path) -> fipe_host::Host {
    fs::write(dir.join("probe.fipe"), include_str!("probe.fipe")).unwrap();
    let path = dir.join("controls.fipe");
    fs::write(&path, include_str!("controls.fipe")).unwrap();
    let calls = dir.join("calls");
    fs::write(&calls, b"").unwrap();
    let mut host =
        fipe_host::Host::new(fipe_host::Policy::new(dir, &[]).unwrap());
    let (result, exit) =
        host.run(&load_checked(&path).unwrap(), &mut &[][..], None);
    let result = result.unwrap();
    assert_eq!(exit, 0, "{result:?}");
    assert_eq!(result.success, b"(7, \"formatted\", 3, 42)\n");
    assert!(result.error.is_empty());
    // Each operation resolves its Sink path, then appends one distinct byte.
    assert_eq!(result.trace.len(), 8);
    assert_eq!(fs::read(&calls).unwrap(), b"gsdp");
    fs::write(calls, b"").unwrap();
    host
}
