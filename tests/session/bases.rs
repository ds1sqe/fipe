//! Types over types of other modules: as used files, as used files on a
//! later line of a session, and as host modules.
use super::*;

/// The diagnostics of `session` over `lines`, with `modules` as its files.
fn run(
    modules: &[(&str, &str)],
    mut session: Session,
    lines: &[&str],
) -> Vec<String> {
    let mut found = Vec::new();
    for line in lines {
        let mut outcome = session.line(line);
        let report = loop {
            match outcome {
                Outcome::Done(report) => break report,
                Outcome::Request(Request::File { stem }) => {
                    let (_, text) =
                        modules.iter().find(|(name, _)| *name == stem).unwrap();
                    let file = Reply::File(Some((*text).into()));
                    outcome = session.reply(file);
                }
                Outcome::Request(request) => panic!("{request:?}"),
            }
        };
        found.extend(report.diagnostics.iter().map(|d| format!("{d:?}")));
    }
    found
}

/// The messages of `lines` over `modules`, which come in order of use.
fn messages(modules: &[(&str, &str)], lines: &str) -> [Vec<String>; 3] {
    let all = [lines];
    let each: Vec<_> = lines.lines().collect();
    let mut declarations = Declarations::new();
    let refused = modules.iter().find_map(|(name, text)| {
        let errors = declarations.module(name, text).err()?;
        Some(errors.iter().map(|e| e.diagnostic(text).1).collect())
    });
    let hosts = refused
        .unwrap_or_else(|| run(modules, Session::new(declarations), &all));
    let files = || Session::new(Declarations::new());
    let all = run(modules, files(), &all);
    [all, run(modules, files(), &each), hosts]
}

fn accepted(modules: &[(&str, &str)], lines: &str) {
    for found in messages(modules, lines) {
        assert!(found.is_empty(), "{modules:?}\n{lines}\n{found:?}");
    }
}

fn refused(modules: &[(&str, &str)], lines: &str, message: &str) {
    for found in messages(modules, lines) {
        assert!(
            found.iter().any(|m| m.contains(message)),
            "{modules:?}\n{lines}\n{found:?}"
        );
    }
}

/// A file's own check counts the file once: 9 types of 16,000 names are
/// within the limit of all bases, and twice that is not.
#[test]
fn a_used_files_own_check_counts_it_once() {
    let base = vec!["Integer"; 16_000].join(" | ");
    let file = (0..9)
        .map(|i| format!("pub type A{i}: {base} where 0 < self"))
        .collect::<Vec<_>>()
        .join("\n");
    let found = run(
        &[("f", &file)],
        Session::new(Declarations::new()),
        &["use f\nx: f.A0 = 5"],
    );
    assert!(found.is_empty(), "{found:?}");
    // The file's own check tells its cycle; the script does not again.
    let found = run(
        &[("m", "pub type V: V | V")],
        Session::new(Declarations::new()),
        &["use m\nx: m.V = 1"],
    );
    let told = found.iter().filter(|m| m.contains("cyclic base")).count();
    assert_eq!(told, 1, "{found:?}");
}

/// A base that reaches itself through a parameter of another type.
#[test]
fn a_cycle_through_a_type_parameter_is_found() {
    for types in [
        "pub type A<T>: T & T\npub type B: A<B> & A<B>",
        "pub type A<T>: T | T\npub type B: A<B> | A<B>",
        "pub type A<T>: T & T\npub type C<T>: A<T> & A<T>\npub type B: C<B> & C<B>",
        "pub type A<S, T>: T & T\npub type B: A<Integer, B> & A<Integer, B>",
        "pub type A<S, T>: C<T, S> & C<T, S>\npub type C<S, T>: S & S\npub type B: A<Integer, B> & A<Integer, B>",
        "pub type A<T>: T & T\npub type B: A<A<B>> & A<A<B>>",
        "pub type A<T>: !T & T\npub type B: !A<B> & A<B>",
        "pub type A<T>: T where True\npub type B: A<Self>",
    ] {
        refused(
            &[("m", types)],
            "use m\nx: m.B = 5",
            "has a cyclic base",
        );
        let own = types.replace("pub ", "");
        let report =
            done(Session::new(host()).line(&format!("{own}\nx: B = 5")));
        assert!(
            format!("{:?}", report.diagnostics).contains("has a cyclic base"),
            "{own}: {:?}",
            report.diagnostics
        );
    }
}

/// An argument counts for the type that writes it, and only where the
/// base reaches its parameter.
#[test]
fn a_type_in_an_argument_is_no_cycle() {
    for (types, value) in [
        (
            "pub type A<T>: T & T\npub type B: A<Vec<B>> where self.len < 9",
            "[[], [[]]]",
        ),
        (
            "pub type A<T>: T & T\npub type B: A<Maybe<B>> & A<Maybe<B>>",
            "Nothing",
        ),
        (
            "pub type A<T>: T & T\npub type B: A<A<A<Integer>>> where 0 < self",
            "5",
        ),
        (
            "pub type A<S, T>: T & T\npub type B: A<B, Integer> where 0 < self",
            "5",
        ),
        (
            "pub type A<T>: T where True\npub type B: A<Integer>  where True",
            "5",
        ),
    ] {
        accepted(&[("m", types)], &format!("use m\nx: m.B = {value}"));
        let own = types.replace("pub ", "");
        ok(&mut Session::new(host()), &format!("{own}\nx: B = {value}"));
    }
}

/// A parameter may have the name of a type of its module, of the Prelude
/// or of a type that the base names in another module.
#[test]
fn a_parameter_named_like_a_type_is_the_parameter() {
    let row =
        "type Row: Cell<Integer> | String\ntype Cell<Row>: Row | Maybe<Row>";
    let public = row.replace("type", "pub type");
    let uses = "f: Row -> Integer = x => 1\nf \"a\"";
    ok(&mut Session::new(host()), &format!("{row}\n{uses}"));
    accepted(
        &[("m", &public)],
        "use m\nf: m.Row -> Integer = x => 1\nf \"a\"",
    );
    accepted(
        &[("m", "pub type Cell<Maybe>: Maybe where True")],
        "use m\nx: m.Cell<Integer> = 5",
    );
    accepted(
        &[
            ("m", "pub type A<T>: T where True"),
            ("n", "use m\npub type B<A>: m.A<A> where True"),
        ],
        "use n\nx: n.B<Integer> = 5",
    );
}
