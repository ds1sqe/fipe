//! Real generated files, final public identities and failure behavior.
mod common;

use common::Fixture;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "doc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str], expected: i32) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_fipe"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
    fn pages(&self, directory: &str) -> BTreeMap<String, String> {
        fs::read_dir(self.0.join(directory))
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let name =
                    path.file_name().unwrap().to_str().unwrap().to_owned();
                assert!(name.is_ascii());
                (name, fs::read_to_string(path).unwrap())
            })
            .collect()
    }
}

fn hex(text: &str) -> String {
    use std::fmt::Write as _;
    let mut output = String::new();
    for byte in text.bytes() {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

// Fixtures contain no authored local destinations except guide.md. Check all actual
// generated Markdown destinations independently of the implementation registry.
fn verify(pages: &BTreeMap<String, String>) {
    let mut count = 0;
    for text in pages.values() {
        for (index, _) in text.match_indices("](") {
            let target = text[index + 2..].split(')').next().unwrap();
            if target == "guide.md" {
                continue;
            }
            let (page, anchor) =
                target.split_once('#').expect("explicit generated anchor");
            assert!(!page.contains('/') && !page.contains(".."));
            let text =
                pages.get(page).unwrap_or_else(|| panic!("missing {page}"));
            assert_eq!(
                text.matches(&format!("<a id=\"{anchor}\"></a>")).count(),
                1,
                "{target}"
            );
            count += 1;
        }
    }
    assert!(count > 0);
}

#[test]
fn attachment_warning_is_labelled_on_the_page() {
    let f = Fixture::new();
    f.file("entry.fipe", "pub f =\n## - absent: Unknown.\nx => x\n");
    let result = f.run(&["doc", "entry.fipe", "-o", "out"], 0);
    assert!(result.stdout.is_empty());
    assert!(result.stderr.is_empty());
    assert!(f.pages("out")["index.md"].contains(
        "Documentation attachment: warning[DOC001] doc.unknown-parameter: \
         documentation names unknown parameter 'absent'.\n"
    ));
}

#[test]
fn final_exports_aliases_members_privacy_and_original_homes() {
    let f = Fixture::new();
    f.file("entry.fipe", "## Entry [`facade.Item`] [`facade.Alias`] [`facade.act`] [`facade.work`] [`facade.item.value`] [`facade.item.get`] [`facade.Item.value`] [`facade.Item.hidden`] [`facade.item.hidden`] [`unknown`] [`fs.list`] [`I64`] [`put`].\n## [guide](guide.md) and `[`literal`]`.\n## ```fipe test\n## put ./effect \"never\"\n## ```\n\npub use facade as api\nuse facade\nuse fs\nuse prelude\nput ./runtime_effect \"never\"\n");
    f.file("facade.fipe", "## Facade [`Item`] [`work`].\n\npub use base.[Item, work, item, Item as Alias, work as act]\npub use self.child as child\n");
    f.file("facade/child.fipe", "## Child.\n\npub child_value = 9\n");
    f.file("base.fipe", "## Base [`Item`] [`item.value`].\n\n## Public type [`Self`] [`Self.value`] [`Self.hidden`].\npub type Item {\n## Public field.\npub value: I64,\n## PRIVATE_FIELD_DOC\nhidden: I64 = 777777\n}\n## Shared implementation prose.\nimpl Item {\n## Public member [`Self.value`].\npub get: Self -> I64 = self => self.value,\n## PRIVATE_MEMBER_DOC\nsecret = self => self.hidden\n}\n## Worker docs.\npub work: I64 -> I64 = x => x + 1\npub item = Item 1\n## OLD_PUBLIC_DOC\npub shadow = 1\nshadow = 2\n## OLD_REPLACED_DOC\npub replaced = 1\n## Final replacement.\npub replaced = 2\n## Private docs.\nprivate_binding = 3\npub type Nominal: Item where True\n");
    f.file("prelude.fipe", "## User prelude file.\n\npub number = 7\n");
    f.run(&["doc", "entry.fipe", "-o", "out"], 0);
    f.run(&["doc", "entry.fipe", "-o", "again"], 0);
    let pages = f.pages("out");
    assert_eq!(pages, f.pages("again"));
    verify(&pages);
    let all = pages.values().cloned().collect::<String>();
    for private in [
        "PRIVATE_FIELD_DOC",
        "PRIVATE_MEMBER_DOC",
        "777777",
        "OLD_PUBLIC_DOC",
        "OLD_REPLACED_DOC",
        "Private docs.",
        "## value `shadow`",
        "## field `Item.hidden`",
        "## member `Item.secret`",
    ] {
        assert!(!all.contains(private), "leaked {private}");
    }
    let base_page = format!("file-{}.md", hex("base"));
    let base = &pages[&base_page];
    for expected in [
        "Final replacement.",
        "Shared implementation prose.",
        "## type `Nominal`",
        "type Nominal: Item",
    ] {
        assert!(base.contains(expected), "missing {expected}");
    }
    assert_eq!(base.matches("Worker docs.").count(), 1);
    assert_eq!(base.matches("## type `Nominal`").count(), 1);
    let facade = &pages[&format!("file-{}.md", hex("facade"))];
    assert!(facade.contains(&format!(
        "[original definition]({base_page}#type-{})",
        hex("Item")
    )));
    assert!(facade.contains(&format!(
        "[original definition]({base_page}#constructor-{}-{})",
        hex("Item"),
        hex("Item")
    )));
    assert!(facade.contains("alias-type-"));
    assert!(facade.contains("alias-constructor-"));
    assert!(facade.contains("## type `Alias`"));
    assert!(facade.contains("## constructor `Alias`"));
    assert!(facade.contains("## value `act`"));
    assert!(pages.contains_key("prelude.md"));
    assert!(pages.contains_key("commands.md"));
    assert!(pages.contains_key(&format!("file-{}.md", hex("prelude"))));
    assert!(pages.contains_key(&format!("host-{}.md", hex("fs"))));
    let entry = &pages["index.md"];
    for expected in [
        "[`facade.Item.hidden`]",
        "[`facade.item.hidden`]",
        "[`unknown`]",
        "[guide](guide.md)",
        "`[`literal`]`",
        "```fipe test\nput ./effect \"never\"\n```",
    ] {
        assert!(entry.contains(expected), "missing {expected}");
    }
    for (name, anchor) in [
        (
            "facade.item.value",
            format!("field-{}-{}", hex("Item"), hex("value")),
        ),
        (
            "facade.item.get",
            format!("member-{}-{}", hex("Item"), hex("get")),
        ),
    ] {
        assert!(
            entry.contains(&format!("[`{name}`]({base_page}#{anchor})")),
            "{entry}"
        );
    }
    assert!(!f.0.join("effect").exists());
    assert!(!f.0.join("runtime_effect").exists());
}

const BODIES: [&str; 2] = [
    "Dividend [`divide`].\n\n| Column | Meaning |\n|---|---|\n| x | First |\n- literal: list\n-> literal return",
    "Nonzero divisor.\n```fipe test\nput ./effect \"never\"\n```\n    indented\n\\path  ",
];

fn divide(style: usize) -> String {
    use std::fmt::Write as _;
    let mut source = String::from(
        "## Arithmetic.\n\n## Divide two numbers.\n## -> Quotient.\n",
    );
    if style == 0 {
        for (name, body) in ["numerator", "denominator"].into_iter().zip(BODIES)
        {
            let mut lines = body.split('\n');
            writeln!(source, "## - {name}: {}", lines.next().unwrap()).unwrap();
            for line in lines {
                writeln!(source, "##   \\ {line}").unwrap();
            }
        }
    }
    source.push_str("pub divide: F64 -> F64 -> F64 =\n");
    if style == 1 || style == 2 {
        for (slot, (name, body)) in ["numerator", "denominator"]
            .into_iter()
            .zip(BODIES)
            .enumerate()
        {
            for (row, line) in body.split('\n').enumerate() {
                let payload = if style == 1 && row == 0 {
                    format!("- {name}: {line}")
                } else {
                    format!("\\{line}")
                };
                writeln!(source, "    ## {}{payload}", "| ".repeat(slot))
                    .unwrap();
            }
        }
    }
    if style == 3 {
        for (name, body) in ["numerator", "denominator"].into_iter().zip(BODIES)
        {
            let mut lines = body.split('\n');
            writeln!(source, "    {name} ## {}", lines.next().unwrap())
                .unwrap();
            for line in lines {
                writeln!(source, "      ## {line}").unwrap();
            }
        }
        source.push_str("    => numerator / denominator\n");
    } else {
        source
            .push_str("    numerator denominator => numerator / denominator\n");
    }
    source
}

#[test]
fn all_four_logical_presentations_and_crlf_generate_identical_rich_prose_once()
{
    let f = Fixture::new();
    let mut expected = None;
    for style in 0..4 {
        for crlf in [false, true] {
            let source = divide(style);
            f.file(
                "arithmetic.fipe",
                &if crlf {
                    source.replace('\n', "\r\n")
                } else {
                    source
                },
            );
            let directory = format!("out-{style}-{crlf}");
            f.run(&["doc", "arithmetic.fipe", "-o", &directory], 0);
            let pages = f.pages(&directory);
            verify(&pages);
            let page = &pages["index.md"];
            for phrase in [
                "Arithmetic.",
                "Divide two numbers.",
                "-> Quotient.",
                "Dividend",
                "Nonzero divisor.",
                "- literal: list",
                "-> literal return",
            ] {
                assert_eq!(page.matches(phrase).count(), 1, "{style} {page}");
            }
            assert!(
                page.contains("| Column | Meaning |\n|---|---|\n| x | First |")
            );
            assert!(page.contains("```fipe test\nput ./effect \"never\"\n```\n    indented\n\\path  "));
            if let Some(expected) = &expected {
                assert_eq!(&pages, expected, "style {style}, CRLF {crlf}");
            } else {
                expected = Some(pages);
            }
        }
    }
    assert!(!f.0.join("effect").exists());
}

#[test]
fn usage_reads_checks_and_existing_destinations_preserve_sentinels() {
    let f = Fixture::new();
    f.file("good.fipe", "pub n = 1\n");
    f.file("bad.fipe", "unknown\n");
    for args in [
        vec!["doc"],
        vec!["doc", "good.fipe"],
        vec!["doc", "good.fipe", "-o"],
        vec!["doc", "good.fipe", "--wat", "-o", "unused"],
        vec!["doc", "good.fipe", "extra", "-o", "unused"],
        vec!["doc", "good.fipe", "-o", "unused", "-o", "other"],
    ] {
        f.run(&args, 2);
    }
    f.run(&["doc", "absent.fipe", "-o", "unused"], 2);
    f.run(&["doc", "bad.fipe", "-o", "unused"], 1);
    assert!(!f.0.join("unused").exists());
    f.file("file", "sentinel file");
    f.file("directory/keep", "sentinel directory");
    for directory in ["file", "directory"] {
        f.run(&["doc", "good.fipe", "-o", directory], 2);
    }
    assert_eq!(
        fs::read_to_string(f.0.join("file")).unwrap(),
        "sentinel file"
    );
    assert_eq!(
        fs::read_to_string(f.0.join("directory/keep")).unwrap(),
        "sentinel directory"
    );
    f.run(&["check", "good.fipe"], 0);
    f.run(&["run", "good.fipe"], 0);
    f.run(&["fmt", "--check", "good.fipe"], 0);
    assert!(!f.0.join("index.md").exists());
    let help = f.run(&["help"], 0);
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("fipe doc FILE -o DIR")
    );
}

#[test]
fn usage_distinguishes_input_output_options_and_source_selection() {
    let f = Fixture::new();
    f.file("a.fipe", "pub n = 1\n");
    for (args, cause) in [
        (&["doc"][..], "CLI009] cli.missing-source"),
        (&["doc", "a.fipe"], "CLI027] cli.doc-output"),
        (&["doc", "a.fipe", "-o"], "CLI005] cli.missing-value"),
        (
            &["doc", "a.fipe", "-o", "out", "-o"],
            "CLI007] cli.repeated-option",
        ),
        (&["doc", "a.fipe", "b.fipe"], "CLI011] cli.extra-source"),
        (
            &["doc", "a.fipe", "--host-profile", "wrong"],
            "CLI008] cli.sources",
        ),
        (&["doc", "a.fipe", "--host"], "CLI004] cli.option"),
    ] {
        let output = f.run(args, 2);
        assert!(output.stdout.is_empty());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(
            message.starts_with(&format!("error[{cause}: ")),
            "{message}"
        );
        assert!(message.contains("\nusage: fipe doc FILE -o DIR "));
    }
    assert!(!f.0.join("out").exists());
    f.file("-a.fipe", "pub n = 1\n");
    f.run(&["doc", "-o", "out", "--", "-a.fipe"], 0);
    assert!(f.0.join("out/index.md").is_file());
}

#[test]
fn generated_anchor_conflicts_leave_the_page_for_inspection() {
    let f = Fixture::new();
    f.file("a.fipe", "## <a id=\"module\"></a>\npub n = 1\n");
    let output = f.run(&["doc", "a.fipe", "-o", "book"], 2);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "fipe doc: index.md#module: error[CLI032] cli.doc-anchor: generated anchor must occur exactly once; incomplete destination book left in place\n"
    );
    let pages = f.pages("book");
    assert_eq!(
        pages["index.md"].matches("<a id=\"module\"></a>").count(),
        2
    );
    f.file("a.fipe", "## <a id=\"note\"></a>\npub n = 1\n");
    let retry = f.run(&["doc", "a.fipe", "-o", "book"], 2);
    assert!(String::from_utf8_lossy(&retry.stderr)
        .starts_with("fipe doc: book: error[CLI028] cli.doc-create: "));
    assert_eq!(f.pages("book"), pages);
    f.run(&["doc", "a.fipe", "-o", "new"], 0);
}

#[cfg(unix)]
#[test]
fn directory_diagnostics_distinguish_original_bytes_and_literal_text() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let f = Fixture::new();
    f.file("a.fipe", "pub n = 1\n");
    for (name, shown) in [
        (OsStr::new("é a\nb"), r"é a\nb"),
        (OsStr::from_bytes(b"word\xff"), r"word\xff"),
        (OsStr::new(r"word\xff"), r"word\\xff"),
        (OsStr::new("word�"), "word�"),
    ] {
        let run = || {
            Command::new(env!("CARGO_BIN_EXE_fipe"))
                .args(["doc", "a.fipe", "-o"])
                .arg(name)
                .current_dir(&f.0)
                .output()
                .unwrap()
        };
        assert!(run().status.success());
        let page = f.0.join(name).join("index.md");
        let original = fs::read(&page).unwrap();
        let output = run();
        assert_eq!(output.status.code(), Some(2));
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.starts_with(&format!(
            "fipe doc: {shown}: error[CLI028] cli.doc-create: "
        )));
        assert_eq!(message.lines().count(), 1);
        assert_eq!(fs::read(page).unwrap(), original);
    }
}

#[cfg(unix)]
#[test]
fn os_paths_symlinks_and_partial_write_failures_are_truthful() {
    use std::{
        ffi::OsString,
        os::unix::{ffi::OsStringExt, fs::symlink},
    };
    let f = Fixture::new();
    f.file("good.fipe", "pub n = 1\n");
    f.file("keep/sentinel", "sentinel");
    symlink("keep", f.0.join("link")).unwrap();
    f.run(&["doc", "good.fipe", "-o", "link"], 2);
    assert_eq!(
        fs::read_to_string(f.0.join("keep/sentinel")).unwrap(),
        "sentinel"
    );
    symlink("missing", f.0.join("dangling")).unwrap();
    f.run(&["doc", "good.fipe", "-o", "dangling"], 2);
    assert!(fs::symlink_metadata(f.0.join("dangling"))
        .unwrap()
        .file_type()
        .is_symlink());
    let name = OsString::from_vec(b"nonutf8-\xff.fipe".to_vec());
    fs::write(f.0.join(&name), "pub n = 1\n").unwrap();
    let output = OsString::from_vec(b"output-\xfe".to_vec());
    let status = Command::new(env!("CARGO_BIN_EXE_fipe"))
        .arg("doc")
        .arg(&name)
        .arg("-o")
        .arg(&output)
        .current_dir(&f.0)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(f.0.join(&output).join("index.md").is_file());
    let long = "z".repeat(140);
    f.file("partial.fipe", &format!("use {long}\npub n = 1\n"));
    f.file(&format!("{long}.fipe"), "pub n = 2\n");
    let output = f.run(&["doc", "partial.fipe", "-o", "partial"], 2);
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("error[CLI029] cli.doc-write: "));
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("incomplete destination partial left in place"));
    assert!(f.0.join("partial").is_dir());
    assert_eq!(
        fs::read_to_string(f.0.join("keep/sentinel")).unwrap(),
        "sentinel"
    );
}

#[test]
fn unicode_aliases_explicit_children_and_unavailable_receivers() {
    let f = Fixture::new();
    f.file("entrée.fipe", "## [`original.unicode_value`] [`renamed.unicode_value`] [`self.child.n`] [`box.hidden`] [`box.missing`]\n\npub use source_api as original\npub use source_api as renamed\npub use self.child\nuse source_api.box\nTrue\n");
    f.file("source_api.fipe", "## Unicode café Ελληνικά 한글.\n\npub unicode_value = 7\npub type Box { pub value: I64, hidden: I64 = 123 }\npub box = Box 1\n");
    f.file("entrée/child.fipe", "pub n = 9\n");
    f.run(&["doc", "entrée.fipe", "-o", "out"], 0);
    let pages = f.pages("out");
    verify(&pages);
    let entry = &pages["index.md"];
    let target = format!(
        "file-{}.md#value-{}",
        hex("source_api"),
        hex("unicode_value")
    );
    assert!(entry.contains(&format!("[`original.unicode_value`]({target})")));
    assert!(entry.contains(&format!("[`renamed.unicode_value`]({target})")));
    assert!(entry.contains("[`box.hidden`]"));
    assert!(entry.contains("[`box.missing`]"));
}

#[test]
fn public_destructuring_exports_keep_their_real_owner_prose() {
    let f = Fixture::new();
    f.file(
        "entry.fipe",
        "## Module.\n\n## Destructured docs.\npub (left, right): I64 * String = (1, \"x\")\n",
    );
    f.run(&["doc", "entry.fipe", "-o", "out"], 0);
    let pages = f.pages("out");
    verify(&pages);
    let page = &pages["index.md"];
    assert!(page.contains("## value `left`"));
    assert!(page.contains("## value `right`"));
    assert_eq!(page.matches("Destructured docs.").count(), 1);
    assert!(page.contains("```fipe\nleft\n```"));
    assert!(page.contains("```fipe\nright\n```"));
    assert!(!page.contains("left: I64 * String"));
    assert!(!page.contains("right: I64 * String"));
}

#[test]
fn private_destructuring_withdraws_an_earlier_public_reexport() {
    let f = Fixture::new();
    f.file(
        "entry.fipe",
        "pub use base.value\n(value, spare) = (2, 3)\n",
    );
    f.file("base.fipe", "pub value = 1\n");
    f.run(&["doc", "entry.fipe", "-o", "out"], 0);
    let pages = f.pages("out");
    verify(&pages);
    assert!(!pages["index.md"].contains("## value `value`"));
    assert!(!pages["index.md"].contains("Re-export of"));
}

#[test]
fn sum_fields_and_derived_or_nonrendered_providers_keep_precise_visibility() {
    let f = Fixture::new();
    f.file("entry.fipe", "## [`Choice`] [`First`] [`item.value`] [`item.eq`] [`private_item.value`] [`identity.missing`]\n\npub type Choice { First(pub value: I64, hidden: I64 = 919191), Second(pub value: String) }\npub type Box: Eq { pub value: I64 }\npub item = Box 1\ntype Private { pub value: I64 }\npub private_item = Private 2\npub identity = x => x\n");
    f.run(&["doc", "entry.fipe", "-o", "out"], 0);
    let pages = f.pages("out");
    verify(&pages);
    let page = &pages["index.md"];
    assert!(page.contains("## field `Choice.First.value`"));
    assert!(page.contains("## field `Choice.Second.value`"));
    assert!(page.contains("[`item.value`](index.md#field-426f78-76616c7565)"));
    for unlinked in [
        "[`item.eq`]",
        "[`private_item.value`]",
        "[`identity.missing`]",
    ] {
        assert!(page.contains(unlinked));
        assert!(!page.contains(&format!("{unlinked}(")));
    }
    for private in [
        "919191",
        "## type `Private`",
        "## field `Private.value`",
        "## field `Choice.First.hidden`",
    ] {
        assert!(!page.contains(private));
    }
}

#[test]
fn host_profiles_document_the_library_and_legacy_is_unchanged() {
    let f = Fixture::new();
    f.file("lib.fipe", "## Arguments [`env.args`] [`path.Path`] [`env.cwd`].\nuse std.env\nuse std.path\npub use std.path.[Path]\n## The arguments, see [`path.parse`].\npub arguments: () -> Result<Vec<String>, env.Error> = _ => env.args ()\n");
    f.run(
        &["doc", "--host-profile", "standard", "lib.fipe", "-o", "out"],
        0,
    );
    let pages = f.pages("out");
    verify(&pages);
    let path = format!("library-{}.md", hex("std.path"));
    let index = &pages["index.md"];
    for link in [
        format!("[original definition]({path}#type-{})", hex("Path")),
        format!("[`path.Path`]({path}#type-{})", hex("Path")),
        format!("[`path.parse`]({path}#value-{})", hex("parse")),
        format!(
            "[`env.cwd`](library-{}.md#value-{})",
            hex("std.env"),
            hex("cwd")
        ),
        format!(
            "[`env.args`](host-{}.md#value-{})",
            hex("environment"),
            hex("args")
        ),
    ] {
        assert!(index.contains(&link), "missing {link}\n{index}");
    }
    assert!(pages[&path].contains("# Library std\\.path"));
    let none = f.run(
        &["doc", "--host-profile", "none", "lib.fipe", "-o", "no"],
        1,
    );
    assert!(String::from_utf8_lossy(&none.stderr)
        .contains("lib.fipe:2:5: error[RES013] resolve.not-exported: the module exports no such name"));
    f.file("std.fipe", "pub x = 1\n");
    f.file("adjacent.fipe", "use std\npub n = 1\n");
    let adjacent = f.run(
        &[
            "doc",
            "--host-profile",
            "standard",
            "adjacent.fipe",
            "-o",
            "a",
        ],
        2,
    );
    assert!(String::from_utf8_lossy(&adjacent.stderr)
        .contains("the adjacent std.fipe would shadow it"));
    for args in [
        vec!["doc", "lib.fipe", "--host-profile", "-o", "unused"],
        vec!["doc", "lib.fipe", "--host-profile", "wat", "-o", "unused"],
        vec![
            "doc",
            "lib.fipe",
            "--host-profile",
            "none",
            "--host-profile",
            "none",
            "-o",
            "unused",
        ],
    ] {
        f.run(&args, 2);
    }
    assert!(!f.0.join("no").exists() && !f.0.join("unused").exists());
    f.file(
        "helper.fipe",
        "## Helper [`Item`].\npub type Item { pub v: I64 }\n",
    );
    f.file("legacy.fipe", "## Entry [`helper.Item`] [`fs.list`].\nuse helper\nuse fs\npub use helper.[Item]\n");
    f.run(&["doc", "legacy.fipe", "-o", "plain"], 0);
    f.run(
        &[
            "doc",
            "--host-profile",
            "legacy",
            "legacy.fipe",
            "-o",
            "named",
        ],
        0,
    );
    assert_eq!(f.pages("plain"), f.pages("named"));
}
