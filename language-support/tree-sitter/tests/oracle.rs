//! The grammar's trees against `fipe_parse::parse`: for every source the crate
//! accepts, the named nodes of the stated kinds agree by kind and byte
//! span; binary operators and pipes agree by operator span, so nesting
//! direction is not asserted. For a source the crate rejects, the tree
//! has an error or missing node overlapping the crate's first
//! diagnostic.

mod common;

use common::{files, root};
use fipe_ast::ast::{
    self, ArgumentKind, Arm, Entry, ExprId, ExprKind, ImplMember, ItemKind,
    Limit, Literal, Member, Module, Name, PatternId, PatternKind, TypeId,
    TypeKind,
};
use fipe_base::token::{self, Written};
use fipe_lex::lex::lex;
use fipe_parse::parse::parse;

use std::path::Path;

/// A compared node: its oracle kind and byte span.
type Node = (&'static str, usize, usize);

/// The `fipe` blocks of the specification's chapters, with their labels.
fn blocks() -> Vec<(String, String)> {
    let dir = root().join("Documentation/spec");
    let mut chapters: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    chapters.sort();
    let mut out = Vec::new();
    for chapter in chapters {
        let text = std::fs::read_to_string(&chapter).unwrap();
        let mut block: Option<(usize, String)> = None;
        for (number, line) in text.lines().enumerate() {
            match &mut block {
                None if line.trim_start() == "```fipe" => {
                    block = Some((number + 1, String::new()));
                }
                Some((start, body)) if line.trim_start() == "```" => {
                    let name = chapter.file_name().unwrap().to_string_lossy();
                    out.push((format!("{name}:{start}"), body.clone()));
                    block = None;
                }
                Some((_, body)) => {
                    body.push_str(line);
                    body.push('\n');
                }
                None => {}
            }
        }
    }
    out
}

#[test]
fn the_corpus_files_parse_as_the_crate_does() {
    let root = root();
    let mut paths = Vec::new();
    for dir in [
        "Documentation",
        "frontend/semantic/prelude",
        "tests/fixtures",
    ] {
        files(&root.join(dir), &mut paths);
    }
    assert!(
        paths.len() >= 15,
        "corpus not found under {}",
        root.display()
    );
    let sources: Vec<_> = paths
        .iter()
        .map(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            (path.display().to_string(), text)
        })
        .collect();
    let (equal, rejected, nodes) = run(&sources);
    assert_eq!(rejected, 0, "the crate rejects a corpus file");
    eprintln!("corpus: {equal} files, {nodes} nodes equal");
}

#[test]
fn the_chapter_blocks_parse_as_the_crate_does() {
    let sources = blocks();
    assert!(sources.len() >= 15, "chapter blocks not found");
    let (equal, rejected, nodes) = run(&sources);
    eprintln!("chapters: {equal} blocks equal ({nodes} nodes), {rejected} rejected with an error node");
}

/// Rows for every form the plan names, the continuation rules and the
/// malformed rows; each runs as its own source.
const ROWS: &[&str] = &[
    "#!/path/to/fipe-runner\n# License\n\n## Module.\n\n## Function.\nf = x => x",
    "## Module only.",
    "##\n\n## First definition.\nx = 1",
    "x = 1\n## Orphan.",
    "x = 1\n## Orphan.\nuse fs",
    "x = 1\n## First.\n\n## Second.\ny = 2",
    "use self.helper",
    "pub use self.helper.[a as first,Point]",
    "use self.helper as h",
    "use self",
    "use .helper",
    "use self..helper",
    // The root path and division.
    "ls /",
    "ls / b",
    "cat (/) other",
    "a / b",
    // A blank line after a pipe ends the line.
    "a |\n\nb",
    // The `if` and `with` heads.
    "if a { b } else { c }",
    "if a { b } else if c { d } else { e }",
    "if f x { y }",
    "if (Point { x: 1 }) == p { b }",
    "if Point { x: 1 } == p { b }",
    "with cwd ./x { ls }",
    "x = if a { 1 } else { 2 }",
    // Continuation.
    "x = 1 +\n  2",
    "x = a\n  | f",
    "x = a\n\n| f",
    "x =\n  1",
    "x =\n\n  1",
    "f = a b if a > b => a,\n  _ b => b",
    "[a,\n  b,\n]",
    "[a\n  b]",
    "f(x,\n  y)",
    "f(x\n  , y)",
    "if a { b }\n\nelse { c }",
    "if a { b }\n# note\nelse { c }",
    "type T: Integer\nwhere self > 0",
    "type T: Integer where\n  self > 0,\n  self < 9",
    "x = a\n  + b\n  - c",
    "x = a\n  == b",
    "x = a\n  / b",
    "ls\n/",
    "x = a |\n  # note\n  b",
    "x = a\n  -1",
    "x = a\n  -b",
    "x = a\n  !b",
    "f: A -> B\n  = x => x",
    "f: A ->\n  B = x => x",
    // Bindings.
    "[x, y] = e",
    "Just x = e",
    "x: I64 = e",
    "id: Integer | String = 3",
    "cmd -c=80",
    "x => y = 1",
    "pub x = 1",
    // Arms.
    "max = a b if a > b => a, _ b => b",
    "f = Just e rest => e",
    "g = Just Just e => e",
    "find x | { [:e] => e.name, [!] => \"-\" }",
    "find x | ([:e] => e.name, [!] => \"-\")",
    "h = (n = 1) => n",
    "find x | {\n  [:e] if e.size > 0 => e.name,\n  [:_] => \"empty\",\n  [!] => \"-\",\n}",
    "x => y => z",
    "[x => 1]",
    // Applications, calls and flags.
    "ls -l -c=80 -c 80 /etc",
    "f(a,b)",
    "f()",
    "f (x)",
    "f (a, b)",
    "f (x,y)",
    "(e).name",
    "f().name",
    "Point(3, 4)",
    "Point -y 4 -x 3",
    "Point.line 2",
    "map .name",
    "add 2 -1",
    "add (2 - 1)",
    "(cat x) > y",
    "add 2 - 1",
    "cat x > y",
    "n * fact (n - 1)",
    // Instances.
    "read<I64> \"3\"",
    "x: Rd<fs> = Rd 4",
    "to<Point> p",
    "a<b",
    "a < b",
    // Outcomes.
    "[:e]",
    "[:]",
    "[!e]",
    "[!]",
    "[(!x)]",
    "[:e] = o",
    // Records, groups, blocks, lists, tuples.
    "Point { x: 1, y: 2 }",
    "Point { x, y }",
    "map { [:e] => e.name, [!] => \"-\" }",
    "(x = 1\n x + 1)",
    "{ a\n  b }",
    "{}",
    "()",
    "(a, b)",
    "(a, b,)",
    "[]",
    "[1, 2, 3]",
    "f (\n  g\n)",
    // Precedence.
    "!a",
    "!!a",
    "a * b + c",
    "a + b * c",
    "a == b",
    "a ++ b",
    "a | b |: c |! d || e && f",
    "a - b - c",
    "a < b < c",
    "a == b == c",
    "a < b == c",
    "!a * b",
    "x = -y",
    "if\n  a { b }",
    "type\nT",
    // Patterns.
    "(a, b) = t",
    "Pt { x, y: 1, .. } = p",
    "(x) = y",
    "\"a\" = x",
    "_ = x",
    "f = (a, b) [c, d] => a",
    // Items.
    "use abc.[a,b]",
    "pub use abc.[a as x,b,Type as Other,] other as renamed",
    "use abc.[\n a,\n b,\n]",
    "use abc.[]",
    "use abc.[\n]",
    "use abc.[a b]",
    "use abc.[a,,b]",
    "use abc.[a] as x",
    "use abc.[sub.[x]]",
    "use abc as x.y",
    "use abc as",
    "as = 1\nas",
    "use as",
    "pub use fs",
    "pub use text.trim",
    "use text 2",
    "use text 0x2",
    "use text -1",
    "use fs",
    "use x.inc x.Point",
    "use text",
    "type Point { pub x: I64, y: I64 = 0 }",
    "type Shape { Circle(r: F64), Rect(w: F64, h: F64), Dot }",
    "type Rd<Api>",
    "type Box<T: Ord = I64> { v: T }",
    "type T: Integer where self > 0",
    "type V: Vec<U8> where self.len < 5",
    "type S { a: I64 } where self.a > 0",
    "impl Point { x (y = 0) => Self { x, y }, pub origin = Self 0 0, show: Self -> String }",
    "impl Point: Show { show = self => \"p\" }",
    "pub len: Vec<a> -> Natural",
    "pub show: Show a => a -> String",
    "pub age: b.age: a => b -> a",
    "ls: (path: Src = ./) -> (long: Bool = False) -> Vec<Entry>",
    "x: A * B -> C = f",
    "x: A & B | !C = y",
    "x: [U8; 4] = y",
    "x: [T; n + 1] = y",
    "x: () -> T = f",
    "x: (A -> B) -> C = f",
    "x: Bits<8> = y",
    "## d\nx = 1",
    "##! m\nx = 1",
    "type P {\n  ## x\n  pub x: I64,\n}",
];

#[test]
fn the_rows_parse_as_the_crate_does() {
    let sources: Vec<_> = ROWS
        .iter()
        .map(|row| ((*row).to_string(), (*row).to_string()))
        .collect();
    let (equal, rejected, nodes) = run(&sources);
    eprintln!("rows: {equal} equal ({nodes} nodes), {rejected} rejected with an error node");
}

/// The modifier is contextual, including its raw-token boundaries.
#[test]
fn inline_pipe_header_doc_boundaries_match_core() {
    let mut sources = Vec::new();
    for newline in ["\n", "\r\n"] {
        for operator in ["|", "|:", "|!", "||", "&&"] {
            for gap in ["", "\n"] {
                let text = format!("1 {operator} ## First.\n{gap}x => x")
                    .replace('\n', newline);
                assert_eq!(
                    parse(lex(&text)).is_ok(),
                    gap.is_empty(),
                    "{text:?}"
                );
                sources.push((format!("{operator} {newline:?} {gap:?}"), text));
            }
        }
    }
    let (equal, rejected, _) = run(&sources);
    assert_eq!((equal, rejected), (10, 10));
}

#[test]
fn resource_headers_match_core_flags_and_name_spans() {
    let rows = [
        "pub type resource Table",
        "type resource Rd<Api>",
        "type resource data",
        "# café\r\npub type resource Table\r\ntype Next",
        "type resource\tTable",
        "type resource\u{2003}Table",
        "type resource \\\nTable",
        "type \\\nresource Table",
        "type resource Table: Integer",
        "type resource Table { value: Integer }",
        "type resource Table where self > 0",
        "resource = 1",
        "f = resource => resource",
        "type Data { resource: Integer }",
        "type resource",
        "type resource<A>",
        "type resource: Integer",
        "type resource { value: Integer }",
        "type resource where self > 0",
        "type resource\nTable",
        "type resource # comment\nTable",
        "type resource; Table",
        "type resource\nwhere self > 0",
        "type\nresource Table",
        "type resource api.Table",
        "type resource ## doc\nTable",
    ];
    for text in rows {
        compare(text, text).unwrap();
        let Ok(module) = parse(lex(text)) else {
            continue;
        };
        let expected: Vec<_> = module
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item(ast::Item {
                    kind: ItemKind::Type { resource, name, .. },
                    ..
                }) => Some((*resource, name.span.start, name.span.end)),
                _ => None,
            })
            .collect();
        let parsed = tree(text);
        let mut actual = Vec::new();
        walk(&parsed, |node| {
            if node.kind() == "type_item" {
                let name = node.child_by_field_name("name").unwrap();
                let modifier = node.child_by_field_name("resource");
                if let Some(modifier) = modifier {
                    assert_eq!(modifier.kind(), "resource_modifier");
                    assert_eq!(&text[modifier.byte_range()], "resource");
                }
                actual.push((
                    modifier.is_some(),
                    name.start_byte(),
                    name.end_byte(),
                ));
            }
        });
        assert_eq!(expected, actual, "{text}");
    }
}

/// The inputs of `test/corpus`, each with whether it is marked `:error`.
fn corpus_tests() -> Vec<(String, String, bool)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("test/corpus");
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    let rule = format!("{}\n", "=".repeat(80));
    let dashes = format!("\n{}\n", "-".repeat(80));
    let mut out = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).unwrap();
        let mut sections = text.split(rule.as_str());
        sections.next();
        while let (Some(header), Some(body)) =
            (sections.next(), sections.next())
        {
            let error = header.lines().any(|line| line == ":error");
            let title = header.lines().next().unwrap_or("").to_string();
            // The blank line before the dashes is no part of the input.
            let input = body.split(dashes.as_str()).next().unwrap_or("");
            let input = input.strip_suffix('\n').unwrap_or(input).to_string();
            let file = path.file_name().unwrap().to_string_lossy();
            out.push((format!("{file}: {title}"), input, error));
        }
    }
    out
}

#[test]
fn the_corpus_tests_parse_as_the_crate_does() {
    let tests = corpus_tests();
    assert!(tests.len() >= 40, "only {} corpus tests", tests.len());
    let mut failures = Vec::new();
    for (label, input, error) in &tests {
        match compare(label, input) {
            Ok(Verdict::Equal(_)) if !error => {}
            Ok(Verdict::Rejected) if *error => {}
            Ok(_) => failures.push(format!(
                "{label}: marked {}, the crate {}",
                if *error { "error" } else { "valid" },
                if *error { "accepts it" } else { "rejects it" },
            )),
            Err(failure) => failures.push(failure),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    eprintln!("corpus tests: {} agree with the crate", tests.len());
}

use compare::{compare, run, tree, walk, Verdict};

#[path = "oracle/compare.rs"]
mod compare;
#[path = "oracle/crate_nodes.rs"]
mod crate_nodes;
