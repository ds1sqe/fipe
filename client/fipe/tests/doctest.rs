//! Real command coverage for documentation execution, ownership and diagnostics.
mod common;

use common::Fixture;
use fipe_base::token;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "doctest-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_fipe"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}
fn out(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
fn doc(code: &str) -> String {
    let mut text = String::from("## ```fipe test\n");
    for line in code.lines() {
        text.push_str("## ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("## ```\n");
    text
}
fn assert_run(f: &Fixture, args: &[&str], status: i32, text: &str) -> Output {
    let output = f.run(args);
    assert_eq!(output.status.code(), Some(status), "{}", out(&output));
    assert!(out(&output).contains(text), "{}", out(&output));
    output
}

#[test]
fn a_test_without_a_final_expression_names_the_place_of_its_fence() {
    let f = Fixture::new();
    for name in ["setup.fipe", "a é b.fipe"] {
        let mut source = doc("True");
        source.push_str(&doc("x = 1"));
        source.push_str(&doc(""));
        f.file(name, &source);
        let output = f.run(&["test", name]);
        assert_eq!(output.status.code(), Some(1), "{}", out(&output));
        let tail = ": error[CLI036] cli.test-expression: test needs a final expression (empty or setup only)\n";
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        for line in [4, 7] {
            let place = format!("{name}:{line}:4");
            assert!(
                text.contains(&format!("FAIL {place}\n{place}{tail}")),
                "{text}"
            );
        }
    }
}

#[test]
fn exact_selection_outcomes_continue_and_normal_commands_do_not_execute() {
    let f = Fixture::new();
    let mut source = String::from("## ```fipe\n## put ./illustrative \"no\"\n## ```\n## ```fipe test extra\n## False\n## ```\n##     ```fipe test\n##     False\n##     ```\n");
    source.push_str(&doc("1 == 1"));
    source.push_str(&doc("False"));
    source.push_str(&doc("7"));
    source.push_str(&doc(""));
    source.push_str(&doc("x = 1"));
    source.push_str(&doc("("));
    source.push_str(&doc("unknown"));
    source.push_str(&doc("True"));
    source.push_str("## ```fipe test\n## True\n");
    f.file("cases.fipe", &source);
    let output = assert_run(
        &f,
        &["test", "cases.fipe"],
        1,
        "2 passed; 7 failed; 9 tests",
    );
    for message in [
        "error[CLI037] cli.test-false: test returned Bool false",
        "error[CLI038] cli.test-value: test returned a non-Bool",
        "error[CLI036] cli.test-expression: test needs a final expression",
        "error[SYN002] syntax.expected: ",
        "error[CLI035] cli.test-fence: unclosed test fence",
    ] {
        assert!(out(&output).contains(message), "{}", out(&output));
    }
    assert_run(&f, &["check", "cases.fipe"], 0, "");
    assert_run(&f, &["run", "cases.fipe"], 0, "");
    assert!(!f.0.join("illustrative").exists());
    f.file("zero.fipe", "## ```fipe\n## False\n## ```\nTrue\n");
    assert_run(&f, &["test", "zero.fipe"], 0, "0 passed; 0 failed; 0 tests");
}

#[test]
fn test_value_help_compares_the_grouped_call() {
    let f = Fixture::new();
    let example = "(double 3) == 6";
    for key in ["CLI038", "cli.test-value"] {
        assert_run(&f, &["help", "error", key], 0, example);
    }
    for (expression, status, message) in [
        (
            "double 3",
            1,
            "entry.fipe:2:4: error[CLI038] cli.test-value:",
        ),
        ("double 3 == 6", 1, "entry.fipe:2:13: error[SYN003]"),
        ("(double 3) == 5", 1, "entry.fipe:2:4: error[CLI037]"),
        (
            example,
            0,
            "ok entry.fipe:1:4\n1 passed; 0 failed; 1 tests\n",
        ),
    ] {
        f.file(
            "entry.fipe",
            &(doc(expression)
                + "pub double: Integer -> Integer = n => n * 2\n"),
        );
        assert_run(&f, &["test", "entry.fipe"], status, message);
    }
}

#[test]
fn each_fragment_error_has_its_own_label_and_location() {
    let f = Fixture::new();
    f.file("many.fipe", &doc("missing == absent"));
    let output = f.run(&["test", "many.fipe"]);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "FAIL many.fipe:1:4\n\
         many.fipe:2:4: error[RES003] resolve.unknown-name: unknown name\n\
         many.fipe:2:15: error[RES003] resolve.unknown-name: unknown name\n"
    );
}
#[test]
fn combined_source_parse_errors_point_into_the_fragment() {
    let f = Fixture::new();
    // The fragment's leading module docs lose their owner after the binding.
    f.file("combined.fipe", &(doc("## Fragment\n\nTrue") + "\nx = 1\n"));
    assert_run(
        &f,
        &["test", "combined.fipe"],
        1,
        "combined.fipe:4:4: error[SYN015] syntax.unattached-doc: doc has no owner",
    );
}
#[test]
fn original_nominal_owner_private_helper_alias_and_supplemental_imports() {
    let f = Fixture::new();
    f.file(
        "entry.fipe",
        "use foo as canonical\nuse bar as helper\nTrue\n",
    );
    f.file("foo.fipe", &(doc("use bar as helper\nhelper.accept (make 7)") + "pub type T { pub x: Integer }\nmake: Integer -> T = x => T { x: x }\n"));
    f.file(
        "bar.fipe",
        "use foo\npub accept: foo.T -> Bool = t => t.x == 7\n",
    );
    assert_run(
        &f,
        &["test", "entry.fipe"],
        0,
        "1 passed; 0 failed; 1 tests",
    );
    // Explicit namespace imports retain public-only access even inside the owner.
    f.file("foo.fipe", &(doc("use foo.make\nTrue") + "pub type T { pub x: Integer }\nmake: Integer -> T = x => T { x: x }\n"));
    assert_run(&f, &["test", "entry.fipe"], 1, "1 failed");
}
#[test]
fn original_root_self_filename_and_inherited_child_alias_use_no_decoys() {
    let f = Fixture::new();
    f.file("actual.fipe", "use self.owner\nTrue\n");
    f.file("actual/owner.fipe", &(doc("use alias.n\nuse bare\nuse self.extra\n(n + bare.n + extra.n) == 21") + "use self.child as alias\n"));
    f.file("actual/owner/child.fipe", "pub n = 7\n");
    f.file("actual/owner/extra.fipe", "pub n = 7\n");
    f.file("bare.fipe", "pub n = 7\n");
    f.file("actual/bare.fipe", "broken syntax (\n");
    f.file("alias.fipe", "broken syntax (\n");
    assert_run(
        &f,
        &["test", "actual.fipe"],
        0,
        "1 passed; 0 failed; 1 tests",
    );
}
#[test]
fn semantic_bool_and_main_prelude_source_labels_do_not_collide() {
    let f = Fixture::new();
    f.file("entry.fipe", "use main\nuse prelude\nTrue\n");
    f.file(
        "main.fipe",
        &(doc("1 == 1") + &doc("False") + "pub n = 1\n"),
    );
    f.file(
        "prelude.fipe",
        &(doc("True") + "pub type Bool { True, False }\n"),
    );
    let output = assert_run(
        &f,
        &["test", "entry.fipe"],
        1,
        "1 passed; 2 failed; 3 tests",
    );
    assert!(
        out(&output).contains("main.fipe:5:4: error[CLI037] cli.test-false: test returned Bool false"),
        "{}",
        out(&output)
    );
    assert!(
        out(&output).contains("prelude.fipe:2:4: error[CLI038] cli.test-value: test returned a non-Bool"),
        "{}",
        out(&output)
    );
}
#[test]
fn faults_report_actual_dependency_and_owning_test_separately() {
    let f = Fixture::new();
    f.file(
        "entry.fipe",
        &(doc("use helper\n(helper.divide 7) == 1") + "True\n"),
    );
    f.file(
        "helper.fipe",
        "pub divide: Integer -> Integer = x => 10 / (x - 7)\n",
    );
    let output = assert_run(&f, &["test", "entry.fipe"], 1, "helper.fipe:1:");
    assert!(
        out(&output).contains("FAIL entry.fipe:1:4"),
        "{}",
        out(&output)
    );
    assert!(
        out(&output).contains("runtime: error[RUN005] run.refuted: division by zero: divisor is 0"),
        "{}",
        out(&output)
    );
}
#[test]
fn std_has_fresh_case_cwd_default_refuses_and_original_main_is_not_setup() {
    let f = Fixture::new();
    let example = "before = ls ./ | len\nput ./marker \"x\"\n(before == 0) && ((ls ./ | len) == 1)";
    f.file(
        "entry.fipe",
        &(doc(example)
            + &doc(example)
            + "put ./entry-main \"must not execute\"\n"),
    );
    assert_run(
        &f,
        &["test", "entry.fipe"],
        1,
        "error[RUN008] run.host: host: Host request refused",
    );
    assert_run(
        &f,
        &["test", "entry.fipe", "--host", "standard"],
        0,
        "2 passed; 0 failed; 2 tests",
    );
    assert!(!f.0.join("marker").exists());
    assert!(!f.0.join("entry-main").exists());
    assert_run(
        &f,
        &["test", "entry.fipe", "--budget", "0"],
        1,
        "runtime: error[RUN001] run.budget: the budget is exhausted",
    );
    for args in [
        vec!["test", "entry.fipe", "--budget", "-1"],
        vec!["test", "entry.fipe", "--compile-budget", "bad"],
        vec!["test", "entry.fipe", "--host", "bad"],
    ] {
        assert_run(&f, &args, 2, "usage: fipe test");
    }
}
#[test]
fn four_parameter_presentations_and_unicode_crlf_transport_maps() {
    let f = Fixture::new();
    for style in 0..4 {
        let mut source = String::from("\u{feff}#!/usr/bin/env -S fipe run\n# License 한.\n\n## Module.\n\n## Divide.\n## -> Quotient.\n");
        if style == 0 {
            source.push_str("## - x: Input é.\n##   \\ ```fipe test\n##   \\ (divide 8.0 2.0) == 4.0\n##   \\ ```\n");
        }
        source.push_str("pub divide: F64 -> F64 -> F64 =\n");
        match style {
            1 => source.push_str("    ## - x: Input é.\n    ## ```fipe test\n    ## (divide 8.0 2.0) == 4.0\n    ## ```\n    ## | - y: Denominator.\n    x y => x / y\n"),
            2 => source.push_str("    ## Input é.\n    ## ```fipe test\n    ## (divide 8.0 2.0) == 4.0\n    ## ```\n    ## | Denominator.\n    x y => x / y\n"),
            3 => source.push_str("    x ## Input é.\n      ## ```fipe test\n      ## (divide 8.0 2.0) == 4.0\n      ## ```\n    y ## Denominator.\n    => x / y\n"),
            _ => source.push_str("    x y => x / y\n"),
        }
        source.push_str("\n## ```fipe\n## put ./illustrative \"no\"\n## ```\n## ```fipe test\n## (divide 8.0 2.0) == 4.0\n## ```\n\nanswer = 42\n");
        for crlf in [false, true] {
            let actual = if crlf {
                source.replace('\n', "\r\n")
            } else {
                source.clone()
            };
            f.file("divide.fipe", &actual);
            assert_run(
                &f,
                &["test", "divide.fipe"],
                0,
                "2 passed; 0 failed; 2 tests",
            );
            let bad = actual.replace("== 4.0", "== 3.0");
            f.file("divide.fipe", &bad);
            let output = assert_run(
                &f,
                &["test", "divide.fipe"],
                1,
                "0 passed; 2 failed; 2 tests",
            );
            let first = bad.find("(divide 8.0 2.0)").unwrap();
            let source = token::Source::new(&bad);
            let (line, col) = source.line_col(first);
            assert!(
                out(&output).contains(&format!(
                    "divide.fipe:{line}:{col}: error[CLI037] cli.test-false: test returned Bool false"
                )),
                "style {style}: {}",
                out(&output)
            );
        }
    }
    assert!(!f.0.join("illustrative").exists());
}

#[test]
fn read_setup_failures_keep_exit_two_and_continue_independent_tests() {
    let f = Fixture::new();
    fs::create_dir(f.0.join("unreadable.fipe")).unwrap();
    f.file("entry.fipe", &(doc("use unreadable\nTrue") + &doc("True")));
    let fragment = assert_run(
        &f,
        &["test", "entry.fipe"],
        2,
        "1 passed; 1 failed; 2 tests",
    );
    assert!(out(&fragment)
        .contains("unreadable.fipe: error[HST001] host.read: cannot read: "));
    assert_run(
        &f,
        &["test", "absent.fipe"],
        2,
        "absent.fipe: error[HST001] host.read: cannot read: ",
    );
}

#[test]
fn real_foreign_compile_and_runtime_faults_preserve_file_main_origin() {
    let f = Fixture::new();
    f.file("entry.fipe", "use foo\nTrue\n");
    f.file(
        "main.fipe",
        "pub fail: Integer -> Integer = n => n / (n - n)\n",
    );
    f.file(
        "foo.fipe",
        &(doc("use main\n(main.fail 7) == 1")
            + &doc("use main\nCompile ((main.fail 7) == 1)")
            + "pub seed = 7\n"),
    );
    let output = assert_run(
        &f,
        &["test", "entry.fipe"],
        1,
        "0 passed; 2 failed; 2 tests",
    );
    assert_eq!(
        out(&output).matches("main.fipe:1:41:").count(),
        2,
        "{}",
        out(&output)
    );
    assert!(
        out(&output).contains("FAIL foo.fipe:1:4"),
        "{}",
        out(&output)
    );
    assert!(
        out(&output).contains("FAIL foo.fipe:5:4"),
        "{}",
        out(&output)
    );
}

#[test]
fn compile_budget_uses_existing_per_evaluation_policy_and_printed_true_is_not_success(
) {
    let f = Fixture::new();
    f.file("entry.fipe", &doc("(Compile (1 + 2)) == 3"));
    assert_run(&f, &["test", "entry.fipe"], 0, "1 passed");
    assert_run(
        &f,
        &["test", "entry.fipe", "--compile-budget", "0"],
        1,
        "budget",
    );
    f.file("entry.fipe", &doc("put out \"True\"\n7"));
    assert_run(
        &f,
        &["test", "entry.fipe", "--host", "standard"],
        1,
        "non-Bool",
    );
}

#[test]
fn private_fields_bindings_and_original_initialization_are_fresh_and_once_per_case(
) {
    let f = Fixture::new();
    f.file("entry.fipe", "use foo as first\nuse foo as second\nTrue\n");
    f.file("foo.fipe", &(doc("use foo as again\n(cat ./counter) == \"x\" && (make 7).x == 7 && left == 3") + &doc("(cat ./counter) == \"x\"") + "pub type T { x: Integer }\nmake = x => T { x: x }\n(left, right) = (3, 4)\npub seed = append ./counter \"x\"\n"));
    assert_run(
        &f,
        &["test", "entry.fipe", "--host", "standard"],
        0,
        "2 passed; 0 failed; 2 tests",
    );
    assert!(!f.0.join("counter").exists());
}

#[cfg(unix)]
#[test]
fn test_command_preserves_non_utf8_paths() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let f = Fixture::new();
    let name = OsString::from_vec(b"test-\xff.fipe".to_vec());
    fs::write(f.0.join(&name), doc("True")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("test")
        .arg(name)
        .current_dir(&f.0)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", out(&output));
}

#[test]
fn selected_long_tilde_fences_and_literal_markdown_protection() {
    let f = Fixture::new();
    f.file("entry.fipe", "## ~~~~fipe test\n## True\n## ~~~~~\n## \n## ````text\n## ```fipe test\n## False\n## ```\n## ````\n## ```fipe test ignored\n## False\n## ```\n");
    assert_run(
        &f,
        &["test", "entry.fipe"],
        0,
        "1 passed; 0 failed; 1 tests",
    );
}

#[test]
fn host_profiles_check_fragments_over_the_library_independently_of_host() {
    let f = Fixture::new();
    f.file(
        "f.fipe",
        &format!(
            "{}use std.path\nuse helper\npub n = 1\n",
            doc("(path.parse \"a/b\" | { Ok p => path.components p, Err _ => [] }) == [\"a\", \"b\"]")
        ),
    );
    f.file(
        "helper.fipe",
        &format!(
            "{}use std.path\nparts = path.parse \"x/y\" | {{ Ok p => path.components p, Err _ => [] }}\n",
            doc("parts == [\"x\", \"y\"]")
        ),
    );
    for args in [
        &["test", "--host-profile", "standard", "f.fipe"][..],
        &[
            "test",
            "f.fipe",
            "--host-profile",
            "none",
            "--host",
            "standard",
        ],
    ] {
        assert_run(&f, args, 0, "2 passed; 0 failed; 2 tests");
    }
    assert_run(
        &f,
        &["test", "f.fipe"],
        1,
        "f.fipe:4:5: error[RES012] resolve.unknown-module: unknown module",
    );
    f.file(
        "e.fipe",
        &format!(
            "{}use std.env\npub n = 1\n",
            doc("(env.args ()) | { Ok _ => True, Err _ => False }")
        ),
    );
    assert_run(
        &f,
        &["test", "--host-profile", "none", "e.fipe"],
        1,
        "e.fipe:4:5: error[RES013] resolve.not-exported: the module exports no such name",
    );
    // `--host` keeps saying who answers: none refuses, the std host has
    // no environment members.
    assert_run(
        &f,
        &["test", "--host-profile", "standard", "e.fipe"],
        1,
        "error[RUN008] run.host: host: Host request refused (--host none)",
    );
    assert_run(
        &f,
        &[
            "test",
            "--host-profile",
            "standard",
            "--host",
            "standard",
            "e.fipe",
        ],
        1,
        "the std host has no environment.args",
    );
    f.file("std.fipe", "pub x = 1\n");
    f.file(
        "adjacent.fipe",
        &format!("{}use std\npub n = 1\n", doc("True")),
    );
    assert_run(
        &f,
        &["test", "--host-profile", "standard", "adjacent.fipe"],
        1,
        "the adjacent std.fipe would shadow it",
    );
    assert_run(
        &f,
        &["test", "adjacent.fipe", "--host-profile", "legacy"],
        0,
        "1 passed; 0 failed; 1 tests",
    );
    for args in [
        &["test", "f.fipe", "--host-profile"][..],
        &["test", "f.fipe", "--host-profile", "wat"],
        &[
            "test",
            "f.fipe",
            "--host-profile",
            "none",
            "--host-profile",
            "none",
        ],
    ] {
        assert_run(&f, args, 2, "usage: fipe test");
    }
}

#[test]
fn fragment_imports_point_to_the_entry_file_or_another_module() {
    let f = Fixture::new();
    f.file("std.fipe", "");
    f.file("leaf.fipe", "## A note.\n\nuse std.path\npub n = 3\n");
    for owner in ["entry.fipe", "child.fipe"] {
        if owner == "child.fipe" {
            f.file("entry.fipe", "use child\n42\n");
        }
        for (source, location) in [
            (doc("use std.path\nTrue"), format!("{owner}:2:8")),
            (
                doc("True") + "##\n" + &doc("use std.path\nTrue"),
                format!("{owner}:6:8"),
            ),
            (
                ("## café\n".to_owned() + &doc("  use std.path\n  True"))
                    .replace('\n', "\r\n"),
                format!("{owner}:3:10"),
            ),
            (doc("use leaf\nTrue"), "leaf.fipe:3:5".into()),
        ] {
            f.file(owner, &(source + "pub n = 1\n"));
            let output = assert_run(
                &f,
                &["test", "--host-profile", "standard", "entry.fipe"],
                1,
                &format!("{location}: error[HST003] host.shadowed: "),
            );
            assert!(String::from_utf8_lossy(&output.stderr)
                .starts_with(&format!("FAIL {owner}:")));
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 failed")
            );
        }
    }
}

#[test]
fn inherited_alias_and_owner_import_have_different_sites() {
    let f = Fixture::new();
    let body =
        doc("use paths.parse\nTrue") + "use std.path as paths\npub n = 1\n";
    f.file("entry.fipe", "use child\n42\n");
    f.file("child.fipe", &body);
    let args = ["test", "entry.fipe", "--host-profile", "none"];
    f.file("paths.fipe", "unused = )");
    assert_run(&f, &args, 0, "1 passed");
    f.file("std.path.fipe", "");
    let fragment = assert_run(
        &f,
        &args,
        1,
        "child.fipe:2:8: error[HST003] host.shadowed: ",
    );
    assert!(out(&fragment).contains("FAIL child.fipe:1:4"));
    f.file("std.fipe", "");
    let owner = assert_run(
        &f,
        &args,
        1,
        "child.fipe:5:5: error[HST003] host.shadowed: ",
    );
    assert!(owner.stdout.is_empty());
    assert!(!out(&owner).contains("FAIL"));
}

#[test]
fn test_host_selection_is_separate_from_sources_and_budgets() {
    let f = Fixture::new();
    for (args, first) in [
        (&["--host", "odd\nname"][..], r"error[CLI034] cli.test-host: --host takes none or standard, got odd\nname"),
        (&["--host"], "error[CLI005] cli.missing-value: --host takes a value"),
        (&["--compile-budget", "1\t2"], r"error[CLI006] cli.budget: --compile-budget takes a nonnegative integer, got 1\t2"),
        (&["--host-profile", "odd"], "error[CLI008] cli.sources: --host-profile takes legacy, standard or none, got odd"),
        (&["--host-profile", "none", "--host-profile"], "error[CLI007] cli.repeated-option: --host-profile is accepted once"),
        (&["b.fipe"], "error[CLI011] cli.extra-source: extra source b.fipe"),
    ] {
        let output = f.run(&[&["test", "a.fipe"][..], args].concat());
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.starts_with(&format!("{first}\nusage: fipe test ")), "{stderr}");
        assert_eq!(stderr.lines().count(), 2);
    }
    f.file("a.fipe", &doc("put out \"test\"\nTrue"));
    let args = [
        "test", "a.fipe", "--host", "none", "--host", "standard", "--budget",
        "0", "--budget", "5000",
    ];
    assert_run(&f, &args, 0, "1 passed");
}

#[test]
fn compile_faults_use_one_line_and_labelled_run_faults_keep_tabs() {
    let f = Fixture::new();
    let source = doc("n: Integer = Compile (fault \"left\\nright\\tend\")\nn")
        + &doc("fault \"one\\ntwo\\tthree\"")
        + &doc("True");
    f.file("entry.fipe", &source);
    let output = f.run(&["test", "entry.fipe"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        output.stdout,
        b"ok entry.fipe:8:4\n1 passed; 2 failed; 3 tests\n"
    );
    assert_eq!(String::from_utf8(output.stderr).unwrap(),
        "FAIL entry.fipe:1:4\n\
         entry.fipe:2:17: error[CHK009] check.message: the value demanded at compile time Faults: left\\nright\\tend\n\
         FAIL entry.fipe:5:4\n\
         entry.fipe:6:4: runtime: error[RUN009] run.message: one\\ntwo\tthree\n"
    );
}

#[cfg(unix)]
#[test]
fn test_paths_keep_the_ok_line_and_show_distinct_diagnostic_fields() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let f = Fixture::new();
    let source = doc("True") + &doc("missing");
    let paths = [
        (OsStr::new("é a\nb.fipe"), r"é a\nb.fipe"),
        (OsStr::from_bytes(b"word\xff.fipe"), r"word\xff.fipe"),
        (OsStr::new(r"word\xff.fipe"), r"word\\xff.fipe"),
        (OsStr::new("word�.fipe"), "word�.fipe"),
    ];
    // Give the three similar names different line numbers in the same
    // directory, so reading another file changes the observed location.
    for (index, (name, _)) in paths.into_iter().enumerate() {
        fs::write(f.0.join(name), "\n".repeat(index) + &source).unwrap();
    }
    for (index, (name, shown)) in paths.into_iter().enumerate() {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
            .arg("test")
            .arg(name)
            .current_dir(&f.0)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "ok {}:{}:4\n1 passed; 1 failed; 2 tests\n",
                name.display(),
                index + 1
            )
        );
        let fence = index + 4;
        let line = index + 5;
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!(
                "FAIL {shown}:{fence}:4\n\
                 {shown}:{line}:4: error[RES003] resolve.unknown-name: unknown name\n"
            )
        );
    }
}

#[test]
fn captured_output_keeps_its_lines_and_the_next_case_runs() {
    let f = Fixture::new();
    let source =
        doc("put out \"first\\nsecond\\tthird\"\nFalse") + &doc("True");
    f.file("entry.fipe", &source);
    let output = f.run(&["test", "entry.fipe", "--host", "standard"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        output.stdout,
        b"ok entry.fipe:5:4\n1 passed; 1 failed; 2 tests\n"
    );
    assert_eq!(String::from_utf8(output.stderr).unwrap(),
        "FAIL entry.fipe:1:4\n\
         entry.fipe:3:4: error[CLI037] cli.test-false: test returned Bool false\n\
         captured output:\nfirst\nsecond\tthirdFalse\n\n"
    );
}

#[cfg(unix)]
#[test]
fn missing_case_directory_reports_each_setup_error_and_counts_the_tests() {
    let f = Fixture::new();
    f.file("entry.fipe", &(doc("True") + &doc("True")));
    let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .args(["test", "entry.fipe", "--host", "standard"])
        .env("TMPDIR", f.0.join("absent"))
        .current_dir(&f.0)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, b"0 passed; 2 failed; 2 tests\n");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        stderr
            .matches(
                "error[CLI039] cli.test-create: cannot create case directory: "
            )
            .count(),
        2
    );
    assert_eq!(stderr.matches("FAIL entry.fipe:").count(), 2);
    assert!(!f.0.join("absent").exists());
}
