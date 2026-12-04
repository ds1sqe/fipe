use fipe_codegen_x64_elf::{elf, lower};
use fipe_native::codec::{NativeInput, Unit};
use std::{path::Path, process::Command};

mod common;

#[test]
fn the_cli_builds_an_object_and_an_executable_of_a_file() {
    let dir = common::scratch("cli");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let host = fixtures.join("../../../tests/fixtures/host");
    let source = fixtures.join("fixtures/first.fipe");
    let cli = |output: &Path, more: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fipe-native"))
            .arg("build")
            .arg(&source)
            .arg("-o")
            .arg(output)
            .arg("--host")
            .arg(&host)
            .args(more)
            .output()
            .unwrap()
    };
    // `--object` writes the object the library makes of the same unit.
    let object = dir.join("first.o");
    assert!(cli(&object, &["--object"]).status.success());
    let main = std::fs::read_to_string(&source).unwrap();
    let declarations = fipe_codegen_x64_elf::host_declarations(&host).unwrap();
    let (_, program) = Unit::new(&main, declarations.clone(), vec![]).unwrap();
    let carried = common::carried(&main, declarations, vec![]);
    let expected = program
        .with_native_transport(|p| lower::object(p, &carried))
        .unwrap();
    assert_eq!(
        std::fs::read(&object).unwrap(),
        elf::write(&expected).unwrap()
    );
    // `--module` carries a file module the source may `use`.
    let examples = fixtures.join("../../../Documentation/examples");
    let geometry = examples.join("geometry.fipe");
    let modules = dir.join("modules.o");
    let built = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(examples.join("05-modules.fipe"))
        .args(["-o", modules.to_str().unwrap(), "--object", "--host"])
        .arg(&host)
        .arg("--module")
        .arg(&geometry)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let main =
        std::fs::read_to_string(examples.join("05-modules.fipe")).unwrap();
    let declarations = fipe_codegen_x64_elf::host_declarations(&host).unwrap();
    let files = vec![(
        String::from("geometry"),
        std::fs::read_to_string(&geometry).unwrap(),
    )];
    let (_, program) =
        Unit::new(&main, declarations.clone(), files.clone()).unwrap();
    let carried = common::carried(&main, declarations, files);
    let expected = program
        .with_native_transport(|p| lower::object(p, &carried))
        .unwrap();
    assert_eq!(
        std::fs::read(&modules).unwrap(),
        elf::write(&expected).unwrap()
    );
    // Linked and run with no host pipe, the std host admits the run
    // first, as `fipe run` does: the conformance host's constant is no
    // member it implements, so the run is refused before any output.
    let executable = dir.join("first");
    let runtime = common::runtime().to_str().unwrap();
    let built = cli(&executable, &["--runtime", runtime]);
    assert!(built.status.success(), "{built:?}");
    let run = Command::new(&executable).output().unwrap();
    assert_eq!(run.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&run.stdout), "");
    assert_eq!(
        String::from_utf8_lossy(&run.stderr),
        format!(
            "the run is not admitted for {}: the std host does not \
             implement this member\n",
            executable.display()
        )
    );
    // A request it cannot read is refused with the usage.
    let refused = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("run")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("usage"));
}

#[test]
fn resource_cli_refuses_before_overwriting_an_object() {
    let dir = common::scratch("resource_refusal");
    let source = dir.join("main.fipe");
    let host = dir.join("host");
    let output = dir.join("sentinel.o");
    std::fs::create_dir(&host).unwrap();
    // A resource behind a callable is an open position; a closed one
    // (`get: () -> Table`) is carried and builds.
    std::fs::write(&source, "use private\nprivate.later ()").unwrap();
    std::fs::write(
        host.join("private.fipe"),
        "pub type resource Table\npub later: () -> ((() -> Table) * Integer)",
    )
    .unwrap();
    std::fs::write(&output, b"preserved").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(&source)
        .arg("--object")
        .arg("--host")
        .arg(&host)
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains(
        "native execution cannot carry this program's values at main bytes"
    ));
    assert_eq!(std::fs::read(&output).unwrap(), b"preserved");
}
