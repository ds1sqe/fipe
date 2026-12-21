//! Formatting, configuration discovery, layout options and safe file updates.

use super::*;

#[cfg(target_os = "linux")]
#[test]
fn shebang_script_runs_after_formatting_with_leading_module_docs() {
    use std::os::unix::fs::{symlink, PermissionsExt as _};

    let dir = scratch("shebang-docs");
    symlink(env!("CARGO_BIN_EXE_fipe"), dir.join("fipe")).unwrap();
    let script = dir.join("main.fipe");
    fs::write(
        &script,
        "#!/usr/bin/env -S fipe run\n# License.\n\n## Module.\n\n## Identity.\npub identity = x => x\nidentity 42\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let formatted = fipe(&dir, &["fmt", "--body=expanded", "main.fipe"], b"");
    assert!(formatted.status.success(), "{formatted:?}");
    assert!(fs::read_to_string(&script)
        .unwrap()
        .starts_with("#!/usr/bin/env -S fipe run\n"));
    let mut paths = vec![dir.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let output = Command::new(&script)
        .current_dir(&dir)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert_eq!(shown(&output), ("42\n".into(), String::new(), 0));
}

fn fmt_command(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("fmt")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn fmt_formats_checks_and_keeps_failed_inputs_unchanged() {
    let dir = scratch("fmt-files");
    let good = dir.join("good.fipe");
    let bad = dir.join("bad.fipe");
    fs::write(&good, "x  =   missing\n").unwrap();
    fs::write(&bad, "x = = 1\n").unwrap();
    let output = fmt_command(&["--check".as_ref(), good.as_os_str()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_to_string(&good).unwrap(), "x  =   missing\n");
    assert_eq!(
        fmt_command(&[good.as_os_str(), bad.as_os_str()])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fs::read_to_string(&good).unwrap(), "x = missing\n");
    assert_eq!(fs::read_to_string(&bad).unwrap(), "x = = 1\n");
    assert_eq!(
        fmt_command(&["--check".as_ref(), good.as_os_str()])
            .status
            .code(),
        Some(0)
    );
    fs::write(dir.join("bytes.fipe"), [255]).unwrap();
    assert_eq!(
        fmt_command(&[bad.as_os_str(), dir.join("bytes.fipe").as_os_str()])
            .status
            .code(),
        Some(2)
    );
    for args in [
        vec![],
        vec!["--unknown".as_ref()],
        vec!["-".as_ref()],
        vec!["--check".as_ref(), "--check".as_ref(), good.as_os_str()],
    ] {
        assert_eq!(fmt_command(&args).status.code(), Some(2));
    }
}

#[test]
fn fmt_readonly_clean_and_check_do_not_require_writing() {
    let dir = scratch("fmt-readonly");
    let path = dir.join("a.fipe");
    fs::write(&path, "x = 1\n").unwrap();
    let permissions = fs::metadata(&path).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(0));
    assert_eq!(
        fmt_command(&["--check".as_ref(), path.as_os_str()])
            .status
            .code(),
        Some(0)
    );
    fs::set_permissions(&path, permissions.clone()).unwrap();
    fs::write(&path, "x  =  1\n").unwrap();
    let mut readonly = fs::metadata(&path).unwrap().permissions();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert_eq!(
        fmt_command(&["--check".as_ref(), path.as_os_str()])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(&path).unwrap(), "x  =  1\n");
    fs::set_permissions(&path, permissions).unwrap();
}

#[cfg(unix)]
#[test]
fn fmt_exact_os_paths_permissions_and_symlinks() {
    use std::os::unix::{
        ffi::OsStringExt,
        fs::{symlink, PermissionsExt},
    };
    let dir = scratch("fmt-os-paths");
    let name = std::ffi::OsString::from_vec(b"bad-\xff.fipe".to_vec());
    let path = dir.join(&name);
    let neighbor = dir.join(name.to_string_lossy().as_ref());
    fs::write(&path, "x  =  1\n").unwrap();
    fs::write(&neighbor, "neighbor bytes").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(0));
    assert_eq!(fs::read_to_string(&path).unwrap(), "x = 1\n");
    assert_eq!(fs::read_to_string(&neighbor).unwrap(), "neighbor bytes");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let link = dir.join("link");
    symlink(&path, &link).unwrap();
    assert_eq!(fmt_command(&[link.as_os_str()]).status.code(), Some(2));
    assert_eq!(fmt_command(&[dir.as_os_str()]).status.code(), Some(2));
    let dash = dir.join("-dash.fipe");
    fs::write(&dash, "x  =  1\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&dir)
        .args(["fmt", "--", "-dash.fipe"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(fs::read_dir(&dir).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".fipe-fmt-")));
}

#[test]
fn fmt_refuses_unsafe_mixed_literal_without_writing() {
    let path = scratch("fmt-mixed-literal").join("mixed.fipe");
    let original = "x = 1\r\ns = re'one\ntwo'\r\n";
    fs::write(&path, original).unwrap();
    assert_eq!(fmt_command(&[path.as_os_str()]).status.code(), Some(1));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn fmt_unsupported_option_keeps_quotes_and_escaped_control_characters() {
    let output = fmt_command(&[std::ffi::OsStr::new("--bad\n\"")]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"fipe fmt: error[CLI004] cli.option: unsupported option \"--bad\\n\\\"\"\n"
    );
}

#[test]
fn fmt_shows_an_empty_path_before_its_refusal() {
    for arguments in [&[""][..], &["--check", ""][..]] {
        let output = fmt_command(
            &arguments
                .iter()
                .map(std::ffi::OsStr::new)
                .collect::<Vec<_>>(),
        );
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            output.stderr,
            b"fipe fmt: \"\": error[CLI052] cli.format-directory: cannot make an empty path absolute\n"
        );
    }
}

#[test]
fn fmt_layout_option_errors_escape_control_characters() {
    let output = fmt_command(&[std::ffi::OsStr::new("--bad\n\t=value")]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        output.stderr,
        b"fipe fmt: error[CLI045] cli.format-setting: bad\\n\\t=value: unknown formatting option or style\n"
    );
}

#[test]
fn fmt_optional_layouts_share_core_options_and_validate_before_writing() {
    let path = scratch("fmt-layout-options").join("input.fipe");
    let source = "type C { short: I64, longer: String }\npub f: I64 -> I64 = x => if x == 0 { 1 } else { x }\nresult = xs | a |: b |! c || d && e\n";
    for width in [17, 80] {
        std::fs::write(&path, source).unwrap();
        let width_flag = format!("--width={width}");
        let mut args = vec![
            "--signature=aligned-arrow".as_ref(),
            "--fields=value-end".as_ref(),
            "--body=expanded".as_ref(),
            "--pipes=indented".as_ref(),
            width_flag.as_ref(),
            path.as_os_str(),
        ];
        let mut options = format::Options {
            width,
            ..format::Options::default()
        };
        for (key, value) in [
            ("signature", "aligned-arrow"),
            ("fields", "value-end"),
            ("body", "expanded"),
            ("pipes", "indented"),
        ] {
            options.set(key, value).unwrap();
        }
        let expected = format::format_with(source, options).unwrap();
        args.insert(0, "--check".as_ref());
        assert_eq!(fmt_command(&args).status.code(), Some(1));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
        args.remove(0);
        assert_eq!(fmt_command(&args).status.code(), Some(0));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        args.insert(0, "--check".as_ref());
        assert_eq!(fmt_command(&args).status.code(), Some(0));
        for invalid in [
            "--body=wide",
            "--fields=bad",
            "--width=0",
            "--unknown=value",
        ] {
            assert_eq!(
                fmt_command(&[invalid.as_ref(), path.as_os_str()])
                    .status
                    .code(),
                Some(2)
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        }
    }
}

#[test]
fn fmt_docs_layouts_share_core_keep_rich_crlf_and_do_not_execute_fences() {
    let directory = scratch("fmt-doc-layouts");
    let path = directory.join("input.fipe");
    let source = "## Arithmetic.\n\n## - x: Résumé [`f`] 😀  \n##   \\ \n##   \\ | Input | Meaning |\n##   \\ |---|---|\n##   \\ ```fipe test\n##   \\ false\n##   \\ ```\npub f: I64 -> I64 = x => x + 1\nf 2\n".replace('\n', "\r\n");
    for style in [
        "preserve",
        "entries",
        "staircase-named",
        "staircase",
        "beside",
    ] {
        fs::write(&path, &source).unwrap();
        let flag = format!("--docs={style}");
        let mut options = format::Options::default();
        options.set("docs", style).unwrap();
        options.set("signature", "aligned-arrow").unwrap();
        options.set("body", "expanded").unwrap();
        let expected = format::format_with(&source, options).unwrap();
        let args = [
            flag.as_ref(),
            "--signature=aligned-arrow".as_ref(),
            "--body=expanded".as_ref(),
            path.as_os_str(),
        ];
        let mut check = vec!["--check".as_ref()];
        check.extend(args);
        assert_eq!(fmt_command(&check).status.code(), Some(1));
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        let output = fmt_command(&args);
        assert_eq!(shown(&output), (String::new(), String::new(), 0));
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        assert_eq!(fmt_command(&check).status.code(), Some(0));
        assert_eq!(
            shown(&fipe(&directory, &["run", "input.fipe"], &[])),
            ("3\n".into(), String::new(), 0)
        );
        for invalid in ["--docs=unknown", "--docs="] {
            assert_eq!(
                fmt_command(&[invalid.as_ref(), path.as_os_str()])
                    .status
                    .code(),
                Some(2)
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }
        assert!(expected.replace("\r\n", "").find('\n').is_none());
    }
}

#[test]
fn fmt_declarations_role_is_explicit_and_preserves_public_spot_admission() {
    let directory = scratch("fmt-declaration-role");
    let path = directory.join("input.fipe");
    for source in [
        "pub f: I64 -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n",
        "pub f: (api: I64) -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n",
    ] {
        let mut options = format::Options::default();
        options.set("docs", "entries").unwrap();
        let expected = format::format_declarations_with(source, options).unwrap();
        fs::write(&path, source).unwrap();
        let output = fmt_command(&["--declarations".as_ref(), "--docs=entries".as_ref(), path.as_os_str()]);
        assert_eq!(shown(&output), (String::new(), String::new(), 0));
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        decl::Declarations::new().module("formatted", &expected).unwrap();
        for invalid in [
            vec!["--declarations".as_ref(), "--declarations".as_ref(), path.as_os_str()],
            vec!["--declarations=script".as_ref(), path.as_os_str()],
        ] {
            assert_eq!(fmt_command(&invalid).status.code(), Some(2));
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        }
    }
    let source =
        "pub f: I64 -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n";
    fs::write(directory.join("--declarations"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .current_dir(&directory)
        .args(["fmt", "--docs=entries", "--", "--declarations"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let mut options = format::Options::default();
    options.set("docs", "entries").unwrap();
    assert_eq!(
        fs::read_to_string(directory.join("--declarations")).unwrap(),
        format::format_with(source, options).unwrap()
    );
}

#[test]
fn fmt_generates_commented_defaults_without_overwriting() {
    let directory = scratch("fmt-generate-config");
    let path = directory.join("fipefmt.yaml");
    let generated = fipe(&directory, &["fmt", "--generate-config"], &[]);
    assert_eq!(shown(&generated), (String::new(), String::new(), 0));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        fipe_host::format::TEMPLATE
    );
    assert_eq!(
        fipe_host::format::options(&directory.join("example.fipe")).unwrap(),
        format::Options::default()
    );
    let checked_sample =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fipefmt.yaml");
    assert_eq!(
        fs::read_to_string(checked_sample).unwrap(),
        fipe_host::format::TEMPLATE
    );
    fs::write(&path, "width: broken\n").unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config"], &[])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "width: broken\n");
    fs::remove_file(&path).unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config", "--width=80"], &[])
            .status
            .code(),
        Some(2)
    );
    assert!(!path.exists());
    fs::create_dir(&path).unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config"], &[])
            .status
            .code(),
        Some(2)
    );
    assert!(path.is_dir());
}

#[cfg(unix)]
#[test]
fn fmt_generation_refuses_symlinks_without_touching_targets() {
    let directory = scratch("fmt-generate-symlink");
    let target = directory.join("target");
    fs::write(&target, "sentinel").unwrap();
    std::os::unix::fs::symlink(&target, directory.join("fipefmt.yaml"))
        .unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "--generate-config"], &[])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "sentinel");
}

#[test]
fn fmt_config_nearest_file_overrides_and_preflights_every_input() {
    let directory = scratch("fmt-config-precedence");
    let child = directory.join("child");
    fs::create_dir(&child).unwrap();
    fs::write(
        directory.join("fipefmt.yaml"),
        "signature: compact\nbody: compact\nwidth: 72\n",
    )
    .unwrap();
    let source = "f: I64 -> I64 = x => if x == 0 { 1 } else { x }\n";
    fs::write(directory.join("first.fipe"), source).unwrap();
    fs::write(child.join("second.fipe"), source).unwrap();
    fs::write(child.join("fipefmt.yaml"), "width: 0\n").unwrap();
    assert_eq!(
        fipe(&directory, &["fmt", "first.fipe", "child/second.fipe"], &[])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        fs::read_to_string(directory.join("first.fipe")).unwrap(),
        source
    );
    fs::write(child.join("fipefmt.yaml"), "width: 60\n").unwrap();
    let formatted =
        fipe(&directory, &["fmt", "first.fipe", "child/second.fipe"], &[]);
    assert_eq!(shown(&formatted), (String::new(), String::new(), 0));
    let mut root_options = format::Options {
        width: 72,
        ..format::Options::default()
    };
    root_options.set("signature", "compact").unwrap();
    root_options.set("body", "compact").unwrap();
    assert_eq!(
        fs::read_to_string(directory.join("first.fipe")).unwrap(),
        format::format_with(source, root_options).unwrap()
    );
    let child_options = format::Options {
        width: 60,
        ..format::Options::default()
    };
    assert_eq!(
        fs::read_to_string(child.join("second.fipe")).unwrap(),
        format::format_with(source, child_options).unwrap()
    );
    fs::write(child.join("second.fipe"), source).unwrap();
    assert_eq!(
        fipe(
            &directory,
            &[
                "fmt",
                "--signature=compact",
                "--body=compact",
                "--width=72",
                "child/second.fipe"
            ],
            &[]
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        fs::read_to_string(child.join("second.fipe")).unwrap(),
        format::format_with(source, root_options).unwrap()
    );
}

#[test]
fn fmt_selected_default_keeps_imported_doctest_context() {
    let directory = scratch("fmt-default-doctest-context");
    fs::write(
        directory.join("main.fipe"),
        "use helper\nhelper.blend 1 2\n",
    )
    .unwrap();
    let source = "## Helper.\n\nanswer = 7\n## Add inputs.\n## - x: First [`blend`] input.\n## - y: Second input.\n##   \\ ```fipe test\n##   \\ answer == 7\n##   \\ ```\npub blend: I64 -> I64 -> I64 = x y => if x == 0 { y } else { x + y }\n";
    fs::write(directory.join("helper.fipe"), source).unwrap();
    let before =
        fipe(&directory, &["test", "main.fipe", "--host", "none"], &[]);
    assert_eq!(
        before.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    assert_eq!(
        shown(&fipe(&directory, &["fmt", "helper.fipe"], &[])),
        (String::new(), String::new(), 0)
    );
    let formatted = fs::read_to_string(directory.join("helper.fipe")).unwrap();
    assert!(
        formatted.find("## answer == 7").unwrap()
            < formatted.find("pub blend:").unwrap()
    );
    let after = fipe(&directory, &["test", "main.fipe", "--host", "none"], &[]);
    assert_eq!(
        after.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&after.stderr)
    );
    assert!(String::from_utf8_lossy(&before.stdout).contains("1 passed"));
    assert!(String::from_utf8_lossy(&after.stdout).contains("1 passed"));
}

#[test]
fn fmt_shows_all_original_source_errors_at_the_check_positions() {
    let dir = scratch("fmt-source-errors");
    let name = "document é.fipe";
    for (source, count) in [
        (
            "\u{feff}#!/usr/bin/env -S fipe run\r\n# Snow 雪\r\n\"left",
            1,
        ),
        ("## café\r\n   a: =\r\n\tb: =\r\n", 2),
        ("\"\\k\"\n\"\\q\"\n", 2),
        ("x = 1 == 2 == 3\n", 1),
    ] {
        fs::write(dir.join(name), source).unwrap();
        let checked = fipe(&dir, &["check", name], &[]);
        assert_eq!(checked.status.code(), Some(1));
        assert_eq!(shown(&checked).1.lines().count(), count);
        for args in [
            &["fmt", name][..],
            &["fmt", "--check", name],
            &["fmt", "--docs=preserve", name],
            &["fmt", "--declarations", name],
        ] {
            let output = fipe(&dir, args, &[]);
            assert_eq!(shown(&output), shown(&checked));
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), source);
        }
    }
}

#[test]
fn fmt_reports_settings_before_sources_and_uses_the_same_entry_for_overrides() {
    let dir = scratch("fmt-setting-labels");
    let child = dir.join("child");
    fs::create_dir(&child).unwrap();
    let file = dir.join("first.fipe");
    let config = child.join("fipefmt.yaml");
    fs::write(&file, "x  =   42\n").unwrap();
    fs::write(&config, "body: wide\nwidth: 0\n").unwrap();
    let (entry, _) = format::Options::default()
        .set_with_entry("body", "wide")
        .unwrap_err();
    assert_eq!(entry.code, "cli.format-body");
    for args in [
        &["fmt", "--body=wide", "first.fipe"][..],
        &["fmt", "first.fipe", "child/missing.fipe"],
        &["fmt", "--body=compact", "child/missing.fipe", "first.fipe"],
    ] {
        let (out, message, status) = shown(&fipe(&dir, args, &[]));
        assert_eq!((out.as_str(), status), ("", 2));
        assert_eq!(message.lines().count(), 1);
        assert!(message.contains(&entry.label().to_string()), "{message}");
        assert_eq!(fs::read(&file).unwrap(), b"x  =   42\n");
    }
    fs::write(&config, "width: 0\nbody: wide\n").unwrap();
    let output = fipe(&dir, &["fmt", "first.fipe", "child/missing.fipe"], &[]);
    assert!(shown(&output).1.contains("error[CLI046] cli.format-width:"));
    assert_eq!(fs::read(&file).unwrap(), b"x  =   42\n");
    fs::write(&config, "width: 80\n").unwrap();
    let output = fipe(&dir, &["fmt", "first.fipe", "child/missing.fipe"], &[]);
    assert!(shown(&output)
        .1
        .contains("error[CLI066] cli.format-metadata:"));
    assert_eq!(fs::read(&file).unwrap(), b"x = 42\n");
}

#[test]
fn fmt_check_and_layout_decisions_keep_distinct_labels() {
    let dir = scratch("fmt-layout-labels");
    let mixed = "x = 1\r\ns = re'one\ntwo'\r\n";
    fs::write(dir.join("mixed.fipe"), mixed).unwrap();
    fs::write(dir.join("spaces.fipe"), "x  =  5").unwrap();
    let output =
        fipe(&dir, &["fmt", "--check", "spaces.fipe", "mixed.fipe"], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        shown(&output).1,
        "spaces.fipe: error[CLI069] cli.format-diff: formatting differs\n\
         mixed.fipe: error[CLI060] cli.format-tokens: Formatting would change the text of a code token.\n"
    );
    let output = fipe(&dir, &["fmt", "--docs=preserve", "mixed.fipe"], &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(shown(&output)
        .1
        .starts_with("mixed.fipe: error[CLI059] cli.format-meaning:"));
    assert_eq!(fs::read_to_string(dir.join("mixed.fipe")).unwrap(), mixed);
    assert_eq!(fs::read(dir.join("spaces.fipe")).unwrap(), b"x  =  5");
}

#[cfg(unix)]
#[test]
fn fmt_keeps_distinct_paths_on_single_diagnostic_lines() {
    use std::os::unix::ffi::OsStrExt;
    let dir = scratch("fmt-path-labels");
    for (bytes, shown_name) in [
        (&b"a\xff"[..], r"a\xff"),
        (br"a\xff", r"a\\xff"),
        ("a\u{fffd}".as_bytes(), "a\u{fffd}"),
        ("a é\nb".as_bytes(), r"a é\nb"),
        ("a é\\nb".as_bytes(), r"a é\\nb"),
    ] {
        let name = OsStr::from_bytes(bytes);
        let parent = dir.join(name);
        fs::create_dir_all(&parent).unwrap();
        let path = parent.join("source.fipe");
        fs::write(&path, "x: =\n").unwrap();
        let message = shown(&fmt_command(&[path.as_os_str()])).1;
        assert_eq!(message.lines().count(), 1);
        assert!(message.ends_with(&format!(
            "/{shown_name}/source.fipe:1:4: error[SYN002] syntax.expected: expected a type\n"
        )), "{message}");
        fs::write(parent.join("fipefmt.yaml"), "\"a\\nb\": wrong").unwrap();
        let message = shown(&fmt_command(&[path.as_os_str()])).1;
        assert_eq!(message.lines().count(), 1);
        assert!(message.ends_with(&format!(
            "/{shown_name}/fipefmt.yaml: error[CLI045] cli.format-setting: a\\nb: unknown formatting option or style\n"
        )), "{message}");
    }
}
