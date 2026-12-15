//! Prepared source routing through the original legacy checker and Session.
use fipe::{
    check::{self, Context},
    decl::Declarations,
    embed::Outcome,
    lex::lex,
    library::{self, Binding, BindingError, Error, Limits, Prepared, Source},
    parse::parse,
    resolve::{self, Origin, Reason, Target},
    session::Session,
    value::Value,
    vm::{Fault, Machine},
};

const LIMITS: Limits = Limits {
    modules: 16,
    source_bytes: 200_000,
};
const ROW: Binding<'_> = Binding {
    owner: "std.env",
    local: "path",
    target: "std.path",
};
const SMALL: &[Source<'_>] = &[
    Source { name: "std", text: "pub use self.path\npub use self.env", dependencies: &["std.path", "std.env"] },
    Source { name: "std.path", text: "pub type Path { pub text: String }\npub value = 9", dependencies: &[] },
    Source { name: "std.env", text: "use path\npub cwd: () -> path.Path = _ => path.Path \"workspace/data\"", dependencies: &["std.path"] },
];

fn prepared(
    sources: &[Source<'_>],
    rows: &[Binding<'_>],
) -> Result<Prepared, Error> {
    library::prepare_bound(
        sources,
        &["std"],
        &Declarations::new(),
        LIMITS,
        rows,
    )
}
fn fixture() -> Prepared {
    prepared(SMALL, &[ROW]).unwrap()
}
fn run(input: &Prepared, source: &str) -> Value {
    let module = parse(lex(source)).unwrap();
    let unit = check::check_prepared_at(
        &module,
        input,
        check::Options::default(),
        None,
    )
    .unwrap();
    match Machine::new(Some(1_000_000)).run(&check::program(&unit)) {
        Outcome::Done(Ok(value)) => value,
        other => panic!("{other:?}"),
    }
}
fn line(session: &mut Session, source: &str) -> fipe::session::Report {
    match session.line(source) {
        Outcome::Done(report) => {
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            report
        }
        Outcome::Request(request) => {
            panic!("unexpected source request {request:?}")
        }
    }
}

#[path = "import_context/aliases.rs"]
mod aliases;
#[path = "import_context/declarations.rs"]
mod declarations;
#[path = "import_context/dependencies.rs"]
mod dependencies;
#[path = "import_context/owners.rs"]
mod owners;
#[path = "import_context/validation.rs"]
mod validation;
#[path = "import_context/withdrawal.rs"]
mod withdrawal;
