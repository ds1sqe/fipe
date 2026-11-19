use std::sync::Mutex;

// An in-flight mkfifo child can hold sockets that another test just closed.
pub(super) fn without_fork(check: impl FnOnce()) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    check()
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) fn create(path: &std::path::Path) {
    without_fork(|| {
        assert!(std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success());
    });
}
