//! The standalone binary's actual object sink, including replacement and errors.
use fipe_codegen_x64_elf::{elf, lower};
use fipe_native::codec::{NativeInput, Unit};
use std::{fs, path::Path, process::Command};
mod common;

fn build(source: &Path, output: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_fipe-native"))
        .arg("build")
        .arg(source)
        .arg("--object")
        .arg("-o")
        .arg(output)
        .output()
        .unwrap()
}

#[test]
fn actual_object_bytes_create_and_truncate_the_destination() {
    let dir = common::scratch("object-bytes");
    let source = dir.join("main.fipe");
    fs::write(&source, "42\n").unwrap();
    let (_, program) = Unit::new("42\n", Vec::new(), Vec::new()).unwrap();
    let carried = common::carried("42\n", Vec::new(), Vec::new());
    let object = program
        .with_native_transport(|p| lower::object(p, &carried))
        .unwrap();
    let expected = elf::write(&object).unwrap();
    let path = dir.join("main.o");
    for old in [None, Some(vec![255; expected.len() + 100])] {
        if let Some(old) = old {
            fs::write(&path, old).unwrap();
        }
        let result = build(&source, &path);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(fs::read(&path).unwrap(), expected);
    }
}

#[test]
fn failed_object_write_keeps_destination_and_exact_path_error() {
    let dir = common::scratch("object-errors");
    let source = dir.join("main.fipe");
    fs::write(&source, "42\n").unwrap();
    let directory = dir.join("destination");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("sentinel"), b"untouched").unwrap();
    for path in [directory.clone(), dir.join("missing/main.o")] {
        let expected = fs::write(&path, b"object").unwrap_err();
        let result = build(&source, &path);
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(result.stderr).unwrap(),
            format!("fipe-native: {}: error[NAT034] native.object-write: {expected}\n",
                fipe_native::display_argument(path.as_os_str()))
        );
    }
    assert_eq!(fs::read(directory.join("sentinel")).unwrap(), b"untouched");
}

#[cfg(unix)]
#[test]
fn missing_output_parent_keeps_the_requested_object_or_executable_name() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = common::scratch("output-spelling");
    fs::write(dir.join("main.fipe"), "42").unwrap();
    for (path, spelling) in [
        (&b"absent/caf\xc3\xa9\xfe"[..], r"absent/café\xfe"),
        (&b"absent/caf\xc3\xa9\\xfe"[..], r"absent/café\\xfe"),
    ] {
        let path = OsStr::from_bytes(path);
        let detail = fs::write(dir.join(path), b"").unwrap_err();
        for (flags, reason) in [
            (&["--object"][..], "error[NAT034] native.object-write"),
            (
                &["--runtime", "unused.a"][..],
                "error[NAT036] native.object-path",
            ),
        ] {
            let result = Command::new(env!("CARGO_BIN_EXE_fipe-native"))
                .current_dir(&dir)
                .args(["build", "main.fipe", "-o"])
                .arg(path)
                .args(flags)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            assert_eq!(
                String::from_utf8(result.stderr).unwrap(),
                format!("fipe-native: {spelling}: {reason}: {detail}\n")
            );
        }
    }
    assert!(!dir.join("absent").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn full_device_reports_original_object_error() {
    let dir = common::scratch("object-full");
    let source = dir.join("main.fipe");
    fs::write(&source, "42\n").unwrap();
    let expected = fs::write("/dev/full", b"object").unwrap_err();
    let result = build(&source, Path::new("/dev/full"));
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(result.stderr).unwrap(),
        format!("fipe-native: /dev/full: error[NAT034] native.object-write: {expected}\n")
    );
}

#[test]
fn host_declarations_print_one_line_per_error() {
    use fipe_native::codec::{Envelope, SourceProfile};
    let host = vec![("fs".to_owned(), "x = 1\nx = 2\nx = 3".to_owned())];
    let expected = "fs:2:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1\n\
                    fs:3:1: error[DCL008] decl.duplicate: already declared: first declared at 1:1";
    assert_eq!(
        Unit::new("1", host.clone(), vec![]).err().unwrap(),
        expected
    );
    let (mut envelope, _) =
        Envelope::new_checked(SourceProfile::None, "1", vec![]).unwrap();
    envelope.declarations = host;
    assert_eq!(envelope.compile_checked().err().unwrap(), expected);
}
