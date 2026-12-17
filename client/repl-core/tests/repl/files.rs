//! File requests, module loading, aliases, visibility and diagnostic locations.

use super::*;

#[test]
fn use_asks_for_the_file_and_resumes() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use geometry.Point\nPoint 1\n:r Point\n");
    let id = file_request(&outs, "geometry.fipe");
    let text = written(
        test_file(&mut repl, &id, "geometry.fipe", Some(GEOMETRY)).unwrap(),
    );
    assert!(
        text.contains("1:1 Point: constructor geometry.Point.Point"),
        "{text}"
    );
}

#[test]
fn load_asks_for_the_stem() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load geometry\n");
    let id = file_request(&outs, "geometry.fipe");
    let text = written(
        test_file(&mut repl, &id, "geometry.fipe", Some(GEOMETRY)).unwrap(),
    );
    assert!(!text.contains("expected F64"), "{text}");
    assert!(text.ends_with("fipe> "), "{text}");
    let text = written(test_feed(&mut repl, b":r geometry.Point 1\n"));
    assert!(text.contains("constructor"), "{text}");
}

#[test]
fn load_takes_a_stem_or_a_path() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load 01-files\n");
    let id = {
        let [Out::Write(bytes), Out::File { id, path }] = outs.as_slice()
        else {
            panic!("{outs:?}")
        };
        assert_eq!(bytes, b"01-files as files\n");
        assert_eq!(path, "01-files.fipe");
        id.clone()
    };
    let text = written(
        test_file(&mut repl, &id, "01-files.fipe", Some("pub k = 1\n"))
            .unwrap(),
    );
    assert_eq!(text, "fipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b":t files.k\n")),
        "files.k: Integer\nexact 1\nknown at compile\nfipe> "
    );
    let outs = test_feed(&mut repl, b":load ./x/y.fipe\n");
    let id = file_request(&outs, "./x/y.fipe");
    let text = written(test_file(&mut repl, &id, "./x/y.fipe", None).unwrap());
    assert!(text.starts_with("1:5: error[RES012] resolve.unknown-module: unknown module\nuse y\n"), "{text}");
    let outs = test_feed(&mut repl, b":load shapes.fipe\n");
    file_request(&outs, "shapes.fipe");
}

#[test]
fn load_requests_the_exact_path_when_a_later_line_closes_it() {
    for ch in ['\x1b', '\x7f', '\u{85}', '\t', 'é'] {
        let mut repl = Repl::new();
        let path = format!("(a\nb{ch}c)/m.fipe");
        assert_eq!(written(test_feed(&mut repl, b":load (a\n")), "....> ");
        let line = format!("b{ch}c)/m\nm.n\n\n");
        let id = file_request(&repl.feed(line.as_bytes()), &path);
        let reply = test_file(&mut repl, &id, &path, Some("pub n = 42\n"));
        assert_eq!(written(reply.unwrap()), "42\nfipe> ");
    }
}

#[test]
fn load_ends_on_the_line_that_closes_the_last_open_bracket() {
    let mut repl = Repl::new();
    let path = "(a\nb\x1bc)/x.fipe";
    let input = b":load (a\nb\x1bc)/x\nd)/m\n\nx.n\n\n";
    let id = file_request(&repl.feed(input), path);
    let reply = test_file(&mut repl, &id, path, Some("pub n = 17\n"));
    assert_eq!(
        written(reply.unwrap()),
        "1:2: error[SYN002] syntax.expected: expected the end of the line\nd)/m\n ^\n17\nfipe> "
    );

    let mut repl = Repl::new();
    let path = "((a\nb\x1bc)/x\nd)/m.fipe";
    assert_eq!(
        written(test_feed(&mut repl, b":load ((a\nb\x1bc)/x\n")),
        "....> "
    );
    let id = file_request(&repl.feed(b"d)/m\nm.n\n\n"), path);
    let reply = test_file(&mut repl, &id, path, Some("pub n = 61\n"));
    assert_eq!(written(reply.unwrap()), "61\nfipe> ");
}

#[test]
fn load_keeps_working_with_an_extra_opener_and_a_control() {
    for dir in [
        "(a\x1bc",
        "a\x7f(é",
        "(a\u{85}c",
        "(a\nb\x1b(c\nd)",
        "(a\tc\nd)",
        "(é가\nd)",
    ] {
        let mut repl = Repl::new();
        let path = format!("{dir}/m.fipe");
        let input = format!(":load {path}\n");
        let id = file_request(&repl.feed(input.as_bytes()), &path);
        let reply = test_file(&mut repl, &id, &path, Some("pub n = 42\n"));
        assert_eq!(written(reply.unwrap()), "fipe> ");
        assert_eq!(written(test_feed(&mut repl, b"m.n\n\n")), "42\nfipe> ");
    }
}

#[test]
fn load_without_a_stem_and_unknown_commands_say_so() {
    let text =
        written(test_feed(&mut Repl::new(), b":load\n:bogus 1\n:ast x\n"));
    assert_eq!(
        text,
        "error[REP009] repl.load-path: missing file name. Use :load <stem or path>\n\
         error[REP005] repl.unknown-command: unknown command :bogus 1\n\
         error[REP006] repl.extra-argument: :ast takes no argument, got `x`\nfipe> "
    );
}

#[test]
fn load_uses_the_original_path_and_prints_one_diagnostic_header() {
    let mut repl = Repl::new();
    let dir = "(é space\nroom\t1)";
    let input = format!(":load {dir}/123.fipe\n:load {dir}/fs.fipe\n");
    assert_eq!(
        written(test_feed(&mut repl, input.as_bytes())),
        "(é space\\nroom\\t1)/123.fipe: error[REP011] repl.module-name: no module name in the file name\n\
         (é space\\nroom\\t1)/fs.fipe: error[REP012] repl.host-module: `fs` is reserved for a host module\nfipe> "
    );
    let path = format!("{dir}/m.fipe");
    let request = test_feed(&mut repl, format!(":load {path}\n").as_bytes());
    let id = file_request(&request, &path);
    let reply =
        test_file(&mut repl, &id, &path, Some("pub n: Integer = True\n"))
            .unwrap();
    assert_eq!(
        written(reply),
        "(é space\\nroom\\t1)/m.fipe:1:18: error[TYP004] type.mismatch: expected Integer, found Bool\n\
         pub n: Integer = True\n                 ^^^^\nfipe> "
    );
}

#[test]
fn a_file_diagnostic_is_located_in_its_file() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load bad\n");
    let id = file_request(&outs, "bad.fipe");
    let text = written(
        test_file(
            &mut repl,
            &id,
            "bad.fipe",
            Some("x = 1\npub g = 1 + \"a\"\n"),
        )
        .unwrap(),
    );
    assert_eq!(
        text,
        "bad.fipe:2:9: error[TYP013] type.no-common-meaning: no meaning reads all literal forms: Whole, Text\n\
         pub g = 1 + \"a\"\n        ^^^^^^^\nfipe> "
    );
}

#[test]
fn a_fault_in_a_loaded_module_is_located_in_that_file() {
    let mut repl = Repl::new();
    written(test_feed(&mut repl, b"a = 1\n\nb = 2\n\n"));
    let outs = test_feed(&mut repl, b"use geo\n\n");
    let id = file_request(&outs, "geo.fipe");
    written(
        test_file(
            &mut repl,
            &id,
            "geo.fipe",
            Some("pub reveal = _ => 7\npub boom = n => n / 0.0\n"),
        )
        .unwrap(),
    );
    let text = written(test_feed(&mut repl, b"geo.boom 1.0\n\n"));
    assert!(
        text.contains("fault at geo.fipe:2:19: error[RUN003] run.not-finite: "),
        "{text}"
    );
    assert!(text.contains("pub boom = n => n / 0.0\n"), "{text}");
    assert!(!text.contains("line 1"), "{text}");
}

#[test]
fn an_absent_file_is_an_unknown_module() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use missing\n\n");
    let id = file_request(&outs, "missing.fipe");
    let text =
        written(test_file(&mut repl, &id, "missing.fipe", None).unwrap());
    assert_eq!(
        text,
        "1:5: error[RES012] resolve.unknown-module: unknown module\nuse missing\n    ^^^^^^^\nfipe> "
    );
}

#[test]
fn a_private_inherent_member_is_named() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use shapes.P\n\n");
    let id = file_request(&outs, "shapes.fipe");
    let text = written(
        test_file(
            &mut repl,
            &id,
            "shapes.fipe",
            Some("pub type P { pub x: I64 }\nimpl P { hidden = self => 1 }\n"),
        )
        .unwrap(),
    );
    assert_eq!(text, "fipe> ");
    let text = written(test_feed(&mut repl, b"P.hidden\n\n"));
    assert!(text.contains("member `hidden` is private"), "{text}");
}

const PRIMES: &str = "pub type Prime { pub n: U64 }
impl Prime { pub check: Prime -> Bool = self => self.n > 1 }
pub next: Prime -> Prime = p => Prime { n: p.n + 1 }
";

#[test]
fn two_types_of_one_name_are_printed_with_their_modules() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use primes.Prime primes.next\n\n");
    let id = file_request(&outs, "primes.fipe");
    written(test_file(&mut repl, &id, "primes.fipe", Some(PRIMES)).unwrap());
    let text = written(test_feed(&mut repl, b"type Prime { s: String }\n\n"));
    assert_eq!(text, "fipe> ");
    let text = written(test_feed(&mut repl, b"next (Prime \"x\")\n\n"));
    assert_eq!(
        text,
        "1:7: error[TYP004] type.mismatch: expected primes.Prime, found session[2].Prime\n\
         next (Prime \"x\")\n      ^^^^^^^^^\nfipe> "
    );
}

#[test]
fn the_identity_and_literal_smokes() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use primes.Prime primes.next\n\n");
    let id = file_request(&outs, "primes.fipe");
    written(test_file(&mut repl, &id, "primes.fipe", Some(PRIMES)).unwrap());
    let text = written(test_feed(&mut repl, b":t Prime.check\n:t 2 + 2.5\n"));
    assert_eq!(text, "Prime.check: Prime -> Bool\nknown at compile\n2 + 2.5: F64\nknown at compile\nheld Size<8>\nfipe> ");
    let text =
        written(test_feed(&mut repl, b"p = Prime 7\n\nnext (p.n + 2)\n\n"));
    assert_eq!(
        text,
        "1:7: error[TYP004] type.mismatch: expected Prime, found Integer\n\
         next (p.n + 2)\n      ^^^^^^^\nfipe> "
    );
}

#[test]
fn load_of_a_second_file_for_a_loaded_module_changes_nothing() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load 01-files\n");
    assert_eq!(outs[0], Out::Write(b"01-files as files\n".to_vec()));
    let id = file_request(&outs[1..], "01-files.fipe");
    written(
        test_file(&mut repl, &id, "01-files.fipe", Some("pub k = 1\n"))
            .unwrap(),
    );
    let text = written(test_feed(&mut repl, b":load 02-files\n"));
    assert_eq!(text, "02-files: already loaded as `files`\nfipe> ");
    assert_eq!(
        written(test_feed(&mut repl, b":t files.k\n")),
        "files.k: Integer\nexact 1\nknown at compile\nfipe> "
    );
    let outs = test_feed(&mut repl, b":load 01-files\n");
    assert_eq!(
        outs,
        [Out::Write(b"01-files as files\nfipe> ".to_vec())],
        "reloading the same file is still allowed"
    );
}

#[test]
fn grouped_import_aliases_survive_file_resume_and_ast_queries() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b"use numbers.[a as first,b]\n\n");
    let id = file_request(&outs, "numbers.fipe");
    let text = written(
        test_file(
            &mut repl,
            &id,
            "numbers.fipe",
            Some("pub a = 3\npub b = 4\npub c = 9"),
        )
        .unwrap(),
    );
    assert!(!text.contains("unknown"), "{text}");
    assert_eq!(repl.complete("fir").candidates, ["first"]);
    let tree = written(test_feed(&mut repl, b":ast\n"));
    assert!(tree.contains("Use numbers.a as first numbers.b"), "{tree}");
    let text = written(test_feed(&mut repl, b"first + b\n\n"));
    assert!(text.contains("7\n"), "{text}");
}

#[test]
fn load_maps_children_beside_the_original_named_file() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load project/01-feature.fipe\n");
    assert_eq!(outs[0], Out::Write(b"01-feature as feature\n".to_vec()));
    let id = file_request(&outs[1..], "project/01-feature.fipe");
    let outs = repl
        .file(&id, "project/01-feature.fipe", Some("pub use self.helper"))
        .unwrap();
    let outs = drain(&mut repl, outs);
    let child = file_request(&outs, "project/01-feature/helper.fipe");
    let outs = repl
        .file(&child, "project/01-feature/helper.fipe", Some("pub x = 7"))
        .unwrap();
    drain(&mut repl, outs);
    let text = written(test_feed(&mut repl, b"feature.helper.x\n\n"));
    assert!(text.contains("7\n"), "{text}");
    written(test_feed(&mut repl, b"use feature as renamed\n\n"));
    assert_eq!(repl.complete("renamed.").candidates, ["helper"]);
    assert_eq!(repl.complete("renamed.helper.").candidates, ["x"]);
    assert_eq!(repl.complete("fea").candidates, ["feature"]);
}
