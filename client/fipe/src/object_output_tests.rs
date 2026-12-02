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
    use std::os::unix::fs::symlink;
    let dir = scratch("bytes");
    let source = dir.join("main.fipe");
    fs::write(&source, "42\n").unwrap();
    let output = dir.join("main");
    let captured = dir.join("captured");
    fs::write(&captured, vec![255; 100_000]).unwrap();
    symlink(&captured, output.with_extension("o")).unwrap();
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
    let error = build(&[
        source.into(),
        "-o".into(),
        output.clone().into(),
        "--runtime".into(),
        dir.join("missing.a").into(),
    ])
    .unwrap_err();
    assert_eq!(error.0, 1);
    assert_eq!(fs::read(&captured).unwrap(), expected);
    assert!(!output.with_extension("o").exists());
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
    let expected = fs::write(&object, b"object").unwrap_err();
    let error = build(&[
        source.into(),
        "-o".into(),
        output.into(),
        "--runtime".into(),
        dir.join("missing.a").into(),
    ])
    .unwrap_err();
    assert_eq!(
        error,
        (1, format!("fipe: {}: {expected}", object.display()))
    );
    assert_eq!(fs::read(object.join("sentinel")).unwrap(), b"untouched");
    fs::remove_dir_all(dir).unwrap();
}
