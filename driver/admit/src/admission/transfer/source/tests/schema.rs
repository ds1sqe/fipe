extern crate std;
use super::super::*;

#[test]
fn generated_transfer_schema_matches_rust_products() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let status = std::process::Command::new(python)
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args(["scripts/generate-source-schemas.py", "--check"])
        .status()
        .expect("run the transfer schema generator with Python 3");
    assert!(status.success(), "regenerate the transfer schema");
}

#[test]
fn source_run_and_code_layouts_are_stable() {
    assert_eq!(core::mem::size_of::<Run>(), 232);
    assert_eq!(core::mem::size_of::<FrozenRun>(), 232);
    assert_eq!(
        core::mem::size_of::<crate::admission::producer::Code>(),
        336
    );
    assert_eq!(core::mem::size_of::<FrozenCode>(), 336);
}
