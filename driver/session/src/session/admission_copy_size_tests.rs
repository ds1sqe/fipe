use super::*;
use crate::{lex::lex, parse::parse};
use alloc::{format, string::ToString};

const HELPER: &str = "pub double = n => n * 2";
const EXTRA: &str = "pub z = 1";
const LINES: [&str; 11] = [
        "trial = n d => if d * d > n { True } else { if n % d == 0 { False } else { trial n (d + 1) } }",
        "is_prime = n => n > 1 && trial n 2",
        "type Prime: Integer where is_prime self",
        "p: Prime = 7",
        "type A: Add { v: F64 }",
        "impl A: Add { add = other self => Self (self.v + other.v) }",
        "impl A { get = self => self.v }",
        "type C { n: Integer }",
        "impl C { n => Self { n: n } }",
        "x = extra.z",
        "use helper\nh = helper.double 2",
    ];
/// The waiting line: `fresh` loads, `bad` does not parse, and it
/// waits for `other`.
const WAITING: &str = "use fresh\nuse bad\nuse other\nfresh.double 1";

fn nodes(m: &Module) -> usize {
    m.entries.len() + m.expressions.len() + m.patterns.len() + m.types.len()
}

fn reply(s: &mut Session, stem: &str, junk: &str) -> Outcome<Report> {
    s.reply(Reply::File(match stem {
        "helper" | "fresh" => Some(HELPER.to_string()),
        "bad" => Some(junk.to_string()),
        _ => None,
    }))
}

struct Fixture {
    s: Session,
    /// The nodes of every accepted line's module.
    line_nodes: usize,
    /// The syntax errors of the unparsable reply.
    errors: usize,
}

/// A session holding every part: accepted lines, a loaded file, a
/// host module, absent and withdrawn names, settled entries, and a
/// line waiting with a loaded file, file errors and an absent stem.
fn fixture() -> Fixture {
    let mut declarations = Declarations::new();
    declarations
        .modules
        .push(crate::decl::Namespace::parse("extra", EXTRA).unwrap());
    let mut s = Session::new(declarations);
    let junk = "\u{1} ".repeat(50);
    let mut line_nodes = 0;
    let finish = |s: &mut Session, text: &str| {
        let mut outcome = s.line(text);
        loop {
            match outcome {
                Outcome::Done(report) => return report,
                Outcome::Request(Request::File { stem }) => {
                    outcome = reply(s, &stem, &junk);
                }
                Outcome::Request(Request::Call { .. }) => unreachable!(),
            }
        }
    };
    let withdrawn = finish(&mut s, "w = 1").accepted.unwrap();
    assert!(s.withdraw(withdrawn).is_some());
    // A refused line leaves `gone` absent before the waiting line.
    assert!(finish(&mut s, "use gone\ngone.y").accepted.is_none());
    for text in LINES {
        let report = finish(&mut s, text);
        assert!(
            report.accepted.is_some(),
            "{text}: {:?}",
            report.diagnostics
        );
        line_nodes += nodes(report.module.as_ref().unwrap());
    }
    let errors = parse(lex(&junk)).unwrap_err().len();
    let mut outcome = s.line(WAITING);
    while let Outcome::Request(Request::File { stem }) = outcome {
        if stem == "other" {
            return Fixture {
                s,
                line_nodes,
                errors,
            };
        }
        outcome = reply(&mut s, &stem, &junk);
    }
    panic!("the line did not wait for `other`");
}

/// `(bytes, entries)` the change removed; it must remove something.
fn removed(name: &str, change: impl FnOnce(&mut Fixture) -> (usize, usize)) {
    let mut f = fixture();
    let before = f.s.admission_copy_size();
    let expected = change(&mut f);
    let after = f.s.admission_copy_size();
    assert_ne!(expected, (0, 0), "{name} is empty in the fixture");
    assert_eq!((before.0 - after.0, before.1 - after.1), expected, "{name}");
}

fn typing_nodes(typed: &Typed) -> usize {
    let expressions = typed.expressions.iter().flatten().map(type_nodes);
    let bindings = typed.bindings.iter().flatten();
    expressions.chain(bindings.map(|s| type_nodes(&s.ty))).sum()
}

/// A tuple doubling the one before it: `a{k}` has a type of
/// `2^(k+1) - 1` nodes, the leaves its integer type. The copy charge
/// grows with those types, not only with the lines' parses.
#[test]
fn a_doubling_type_counts_its_nodes() {
    let mut s = Session::new(Declarations::new());
    let accept = |s: &mut Session, text: &str| match s.line(text) {
        Outcome::Done(report) => assert!(
            report.accepted.is_some(),
            "{text}: {:?}",
            report.diagnostics
        ),
        Outcome::Request(_) => unreachable!(),
    };
    accept(&mut s, "a0 = 1");
    let mut last = s.admission_copy_size().1;
    for k in 0..10 {
        accept(&mut s, &format!("a{} = (a{k}, a{k})", k + 1));
        let entries = s.admission_copy_size().1;
        // At least the new binding's type, held once by the frame's
        // bindings and once by the line's own binding.
        let size = (1 << (k + 2)) - 1;
        assert!(
            entries - last >= 2 * size,
            "a{}: {} < {}",
            k + 1,
            entries - last,
            2 * size
        );
        last = entries;
    }
    assert!(last > 4 << 11, "{last}");
    // A later line solving a weak variable puts its type in the frame.
    accept(&mut s, "[empty] = [[]]");
    accept(&mut s, "fixed: [Integer; 0] = empty");
    let before = s.admission_copy_size().1;
    let weak = core::mem::take(&mut s.frame.weak);
    let types: usize = weak.bindings().iter().flatten().map(type_nodes).sum();
    assert!(types > 0);
    assert_eq!(before - s.admission_copy_size().1, types);
}

fn len(texts: &[String]) -> usize {
    texts.iter().map(String::len).sum()
}

#[test]
fn each_part_of_the_session_counts_once() {
    removed("source", |f| (core::mem::take(&mut f.s.source).len(), 0));
    removed("lines", |f| {
        f.s.lines.clear();
        (LINES.iter().map(|text| text.len()).sum(), 0)
    });
    removed("files", |f| {
        assert_eq!(f.s.files.len(), 2);
        f.s.files = Files::Owned(Vec::new());
        (2 * HELPER.len(), 2 * nodes(&parse(lex(HELPER)).unwrap()))
    });
    removed("declaration module", |f| {
        f.s.declarations.modules.clear();
        (EXTRA.len(), nodes(&parse(lex(EXTRA)).unwrap()))
    });
    removed("absent", |f| {
        assert_eq!(f.s.absent, ["gone", "bad"]);
        f.s.absent.clear();
        ("gonebad".len(), 0)
    });
    removed("withdrawn", |f| {
        assert!(f.s.withdrawn.contains("w"));
        (
            len(&core::mem::take(&mut f.s.withdrawn)
                .into_iter()
                .collect::<Vec<_>>()),
            0,
        )
    });
}

#[test]
fn each_entry_count_counts_once() {
    type Take = fn(&mut Frame) -> usize;
    let frame: [(&str, Take); 7] = [
        ("values", |f| core::mem::take(&mut f.accepted.values).len()),
        ("types", |f| core::mem::take(&mut f.accepted.types).len()),
        ("locals", |f| {
            let locals = core::mem::take(&mut f.locals);
            locals.len()
                + locals
                    .values()
                    .map(|l| {
                        type_nodes(&l.scheme.ty)
                            + l.owner.as_ref().map_or(0, type_nodes)
                    })
                    .sum::<usize>()
        }),
        ("facts", |f| core::mem::take(&mut f.facts).len()),
        ("impls", |f| core::mem::take(&mut f.accepted.impls).len()),
        ("members", |f| {
            core::mem::take(&mut f.accepted.members).len()
        }),
        ("constructors", |f| {
            core::mem::take(&mut f.accepted.constructors).len()
        }),
    ];
    for (name, take) in frame {
        removed(name, |f| (0, take(&mut f.s.frame)));
    }
    // A line's module adds its nodes and no bytes, and its typing the
    // nodes of its expressions' and bindings' types.
    // Isolate the parsed and typed lines from the frame's other charges.
    let mut f = fixture();
    for (_, take) in frame {
        take(&mut f.s.frame);
    }
    f.s.frame.weak = crate::types::Subst::default();
    let before = f.s.admission_copy_size();
    let accepted = core::mem::take(&mut f.s.frame);
    let types: usize = accepted
        .lines()
        .iter()
        .map(|l| typing_nodes(&l.typed))
        .sum();
    assert!(types > 0);
    let after = f.s.admission_copy_size();
    assert_eq!(
        (before.0 - after.0, before.1 - after.1),
        (0, f.line_nodes + types),
        "frame lines"
    );
    removed("declared expressions", |f| {
        (0, f.s.declared.expressions.take().len())
    });
    // The declared cache's checked files are not counted: a unit
    // clears them when it ends, and `inherit` does not copy them.
    removed("declared values", |f| (0, f.s.declared.values.take().len()));
    removed("settled", |f| {
        let settled = f.s.settled(None).len();
        f.s.settled.clear();
        (0, settled)
    });
    removed("table nodes", |f| {
        let nodes = f.s.admission_tables().unwrap().nodes.len();
        f.s.index = None;
        (0, nodes)
    });
}

#[test]
fn each_part_of_a_waiting_line_counts_once() {
    fn pending(f: &mut Fixture) -> &mut Pending {
        f.s.pending.as_mut().unwrap()
    }
    removed("waiting text", |f| {
        assert_eq!(pending(f).text, WAITING);
        (core::mem::take(&mut pending(f).text).len(), 0)
    });
    removed("waiting stem", |f| {
        (pending(f).waiting.take().unwrap().len(), 0)
    });
    removed("waiting absent", |f| {
        assert_eq!(pending(f).absent, ["bad"]);
        (len(&core::mem::take(&mut pending(f).absent)), 0)
    });
    removed("waiting loaded", |f| {
        assert_eq!(pending(f).loaded, ["fresh"]);
        (len(&core::mem::take(&mut pending(f).loaded)), 0)
    });
    removed("absent before", |f| {
        assert_eq!(pending(f).absent_before, ["gone"]);
        (len(&core::mem::take(&mut pending(f).absent_before)), 0)
    });
    // Each file error is an entry holding its file's stem.
    removed("waiting errors", |f| {
        let errors = core::mem::take(&mut pending(f).errors);
        assert_eq!(errors.len(), f.errors);
        ("bad".len() * f.errors, f.errors)
    });
}
