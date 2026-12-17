use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("cli-object-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn native_build_writes_exact_prelink_bytes_without_removing_the_target() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    // Give this build its own cc without changing PATH for other tests.
    const CHILD: &str = "FIPE_TEST_RECORD_OBJECT";
    if std::env::var_os(CHILD).is_some() {
        let error = build(&[
            "main.fipe".into(),
            "-o".into(),
            "main".into(),
            "--runtime".into(),
            "missing.a".into(),
        ])
        .unwrap_err();
        assert_eq!(error.0, 1);
        return;
    }
    let dir = scratch("bytes");
    fs::write(dir.join("main.fipe"), "42\n").unwrap();
    let target = dir.join("target");
    fs::write(&target, b"untouched").unwrap();
    symlink(&target, dir.join("main.o")).unwrap();
    let cc = dir.join("cc");
    fs::write(&cc, "#!/bin/sh\n/bin/cat \"$1\" > captured\nexit 1\n").unwrap();
    fs::set_permissions(&cc, fs::Permissions::from_mode(0o700)).unwrap();
    let host = fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect();
    let recorded = Recorded::default();
    let (unit, program) =
        Unit::new_cached("42\n", host, Vec::new(), &recorded).unwrap();
    let legacy = SourceProfile::Legacy;
    let carried = codec::embedded(&unit.encode(), legacy, recorded);
    let object = program
        .with_native_transport(|p| lower::object(p, &carried))
        .unwrap();
    let expected = elf::write(&object).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "object_output_tests::native_build_writes_exact_prelink_bytes_without_removing_the_target"])
        .current_dir(&dir)
        .env(CHILD, "1")
        .env("PATH", &dir)
        .output()
        .unwrap();
    assert!(child.status.success(), "{child:?}");
    assert_eq!(fs::read(dir.join("captured")).unwrap(), expected);
    assert_eq!(fs::read_link(dir.join("main.o")).unwrap(), target);
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 5);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn object_error_has_original_path_context_and_preserves_destination() {
    let dir = scratch("error");
    let source = dir.join("main.fipe");
    fs::write(&source, "42\n").unwrap();
    let output = dir.join("main");
    let object = output.with_extension("o");
    fs::create_dir(&object).unwrap();
    fs::write(object.join("sentinel"), b"untouched").unwrap();
    let try_build = |output: &Path| {
        build(&[
            source.clone().into(),
            "-o".into(),
            output.into(),
            "--runtime".into(),
            dir.join("missing.a").into(),
        ])
        .unwrap_err()
    };
    let link_error = try_build(&output);
    assert_eq!(link_error.0, 1);
    assert!(link_error.1.contains("missing.a"), "{link_error:?}");
    // A file in place of the output parent prevents a real write.
    let refused = object.join("sentinel/main");
    let expected = fs::write(&refused, b"object").unwrap_err();
    let error = try_build(&refused);
    assert_eq!(
        error,
        (
            1,
            format!(
                "fipe: {}: error[NAT036] native.object-path: {expected}",
                fipe_native::display_argument(refused.as_os_str())
            )
        )
    );
    assert_eq!(fs::read(object.join("sentinel")).unwrap(), b"untouched");
    assert_eq!(fs::read_dir(&object).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_dir_all(dir).unwrap();
}
