use super::*;
use crate::hir::origin::Origin;
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::RunLimits;
use crate::meter::RunMeter;

/// Check the declarations with or without the probe memo. Record the
/// Debug output, run charges and stored probe count.
fn run(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    capture: bool,
    limits: RunLimits,
    bypass: bool,
) -> (String, crate::meter::Charges, usize) {
    run_at(
        declarations,
        files,
        capture,
        limits,
        Limits::default(),
        bypass,
    )
}

fn run_at(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    capture: bool,
    limits: RunLimits,
    declaration_limits: Limits,
    bypass: bool,
) -> (String, crate::meter::Charges, usize) {
    let meter = Rc::new(RunMeter::new(limits));
    let mut probes = Probes {
        bypass,
        ..Probes::default()
    };
    let outcome = check_with(
        declarations,
        SourceContext::raw(files),
        declaration_limits,
        capture,
        Some(Rc::clone(&meter)),
        &mut probes,
    );
    let stored = probes.done.values().map(Vec::len).sum();
    (alloc::format!("{outcome:?}"), meter.charges(), stored)
}

/// Memoization preserves checked declarations, refusals and charges.
fn same(
    declarations: &Declarations,
    files: &[(String, ast::Module)],
    capture: bool,
) {
    let (fresh, charges, all) =
        run(declarations, files, capture, RunLimits::default(), true);
    assert!(fresh.starts_with("Ok("), "{fresh}");
    let (memo, memo_charges, distinct) =
        run(declarations, files, capture, RunLimits::default(), false);
    assert_eq!(fresh, memo);
    assert_eq!(charges, memo_charges);
    assert!(distinct <= all);
    let exact = RunLimits {
        nodes: charges.nodes,
        edges: charges.edges,
        members: charges.members,
        work: charges.work,
    };
    let mut cuts = vec![exact];
    for amount in [0, 1] {
        cuts.extend([
            RunLimits {
                nodes: charges.nodes.saturating_sub(amount),
                ..exact
            },
            RunLimits {
                edges: charges.edges.saturating_sub(amount),
                ..exact
            },
            RunLimits {
                members: charges.members.saturating_sub(amount),
                ..exact
            },
            RunLimits {
                work: charges.work.saturating_sub(amount as u64),
                ..exact
            },
        ]);
    }
    for cut in cuts {
        let fresh = run(declarations, files, capture, cut, true);
        let memo = run(declarations, files, capture, cut, false);
        assert_eq!((fresh.0, fresh.1), (memo.0, memo.1));
    }
    let mut probes = Probes::default();
    check_with(
        declarations,
        SourceContext::raw(files),
        Limits::default(),
        capture,
        None,
        &mut probes,
    )
    .unwrap();
    let exact = probes.usage.unwrap();
    for limits in [
        exact,
        Limits {
            modules: exact.modules.saturating_sub(1),
            ..exact
        },
        Limits {
            members: exact.members.saturating_sub(1),
            ..exact
        },
        Limits {
            nodes: exact.nodes.saturating_sub(1),
            ..exact
        },
        Limits {
            work: exact.work.saturating_sub(1),
            ..exact
        },
    ] {
        let fresh = run_at(
            declarations,
            files,
            capture,
            RunLimits::default(),
            limits,
            true,
        );
        let memo = run_at(
            declarations,
            files,
            capture,
            RunLimits::default(),
            limits,
            false,
        );
        assert_eq!((fresh.0, fresh.1), (memo.0, memo.1));
    }
}

#[test]
fn std_prelude_context_is_unchanged_and_reuses_probes() {
    let declarations = Declarations::new();
    same(&declarations, &[], true);
    let (_, _, all) = run(&declarations, &[], true, RunLimits::default(), true);
    let (_, _, distinct) =
        run(&declarations, &[], true, RunLimits::default(), false);
    // Natural's and U8's predicates are probed once per projector.
    assert!(distinct * 10 < all, "{distinct} of {all}");
}

#[test]
fn host_predicates_defaults_and_files_are_unchanged() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub type Positive: Integer where self > 0\n\
             pub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\n\
             helper: Vec<a> -> Integer = xs => 0\n\
             pub read: R<a> -> Integer\n\
             pub small: (x: U8) -> (y: Positive) -> Natural",
        )
        .unwrap();
    let file = crate::parse::parse(crate::lex::lex(
        "use host\npub twice: (n: U8) -> Natural = n => n\npub size = host.read",
    ))
    .unwrap();
    let files = [(String::from("main"), file)];
    same(&declarations, &files, true);
    same(&declarations, &files, false);
}

#[test]
fn custom_prelude_predicates_and_defaults_keep_exact_charges() {
    let mut declarations = Declarations::new();
    let text = alloc::format!("{}\npub type Strict: Integer where self > 1\npub own: (x: Integer = 1) -> Strict\n", crate::decl::prelude_source());
    declarations.prelude =
        crate::decl::Namespace::parse("prelude", &text).unwrap();
    same(&declarations, &[], true);
}

#[test]
fn invalid_metadata_keeps_refusal_and_charges() {
    let mut declarations = Declarations::new();
    declarations
        .module("m", "pub call: Integer -> Integer")
        .unwrap();
    declarations.modules[0].values[0].name.clear();
    for capture in [false, true] {
        let fresh =
            run(&declarations, &[], capture, RunLimits::default(), true);
        let memo =
            run(&declarations, &[], capture, RunLimits::default(), false);
        assert!(fresh.0.starts_with("Err("));
        assert_eq!((fresh.0, fresh.1), (memo.0, memo.1));
    }
}

/// `one`'s default is probed in its own context and in edited copies,
/// and `Positive`'s predicate with self as its owner. Modules `m` and
/// `n` share this text, so their expressions share indices.
const PROBED: &str = "pub type Positive: Integer where self > 0\n\
     helper: Vec<a> -> Integer = xs => 0\n\
     pub one: (x: Vec<Integer>) -> (y: Integer = (helper x)) -> Integer\n\
     pub two: (x: Vec<b>) -> (w: c) -> Integer\n\
     pub small: (x: Positive) -> Natural";

struct Fixture {
    declarations: Declarations,
    checked_declarations: CheckedDeclarations,
}

impl Fixture {
    fn new() -> Self {
        let mut declarations = Declarations::new();
        declarations.module("m", PROBED).unwrap();
        declarations.module("n", PROBED).unwrap();
        let checked_declarations = check_with(
            &declarations,
            SourceContext::raw(&[]),
            Limits::default(),
            false,
            None,
            &mut Probes::default(),
        )
        .unwrap();
        Self {
            declarations,
            checked_declarations,
        }
    }
    fn member(&self, module: &str, name: &str) -> SourceContract {
        let origin = Origin::Host(String::from(module));
        (**self
            .checked_declarations
            .members
            .iter()
            .find(|c| c.member.origin == origin && c.member.name == name)
            .unwrap())
        .clone()
    }
    fn positive(&self) -> crate::typed::contract::Named {
        self.member("m", "small")
            .named
            .into_iter()
            .find(|named| !named.predicates.is_empty())
            .unwrap()
    }
}

/// One `Projector::probe` call: the contexts it sees and its inputs.
struct Step {
    contexts: Vec<SourceContract>,
    named: Vec<crate::typed::contract::Named>,
    source: SourceExpression,
    spots: Vec<(String, Span)>,
}

impl Step {
    /// The default of `contract`'s last place, in that contract.
    fn default(contract: SourceContract) -> Self {
        let source = contract.places.last().unwrap().default.clone();
        let source = source.unwrap();
        let (spots, _) = code_scope(&source.module, source.value);
        Self {
            contexts: vec![contract],
            named: Vec::new(),
            source,
            spots,
        }
    }
    /// The first predicate of `named`.
    fn predicate(named: crate::typed::contract::Named) -> Self {
        let source = named.predicates[0].clone();
        let (spots, _) = code_scope(&source.module, source.value);
        Self {
            contexts: Vec::new(),
            named: vec![named],
            source,
            spots,
        }
    }
}

/// Runs `steps` on one projector, with the memo on or bypassed: each
/// result, the final checked decisions, and the stored probe count.
fn probe_all(
    fixture: &Fixture,
    steps: &[Step],
    bypass: bool,
) -> (Vec<String>, String, usize) {
    let mut meter = DeclarationMeter::new(Limits::default());
    let mut probes = Probes {
        bypass,
        ..Probes::default()
    };
    let mut projector = Projector::new(
        &fixture.declarations,
        SourceContext::raw(&[]),
        &fixture.checked_declarations.members,
        &fixture.checked_declarations.checked,
        &mut meter,
        &mut probes,
    );
    let results = steps
        .iter()
        .map(|step| {
            projector.contexts.clone_from(&step.contexts);
            projector.named_contexts.clone_from(&step.named);
            let result = projector.probe(&step.source, &step.spots);
            alloc::format!("{result:?}")
        })
        .collect();
    let checked = alloc::format!("{:?}", projector.checked);
    (results, checked, probes.done.values().map(Vec::len).sum())
}

/// Probes one expression twice with inputs that differ in one key
/// component. The results differ, so a memo that drops the component
/// returns the first result again where a bypassed run does not.
fn distinct(fixture: &Fixture, first: Step, second: Step) {
    let steps = [first, second];
    let fresh = probe_all(fixture, &steps, true);
    assert!(fresh.0[0].starts_with("Ok(Some("), "{}", fresh.0[0]);
    assert_ne!(fresh.0[0], fresh.0[1]);
    let memo = probe_all(fixture, &steps, false);
    assert_eq!(fresh.0, memo.0);
    assert_eq!(fresh.1, memo.1);
}

#[test]
fn probe_memo_keys_the_result_type() {
    let fixture = Fixture::new();
    let one = fixture.member("m", "one");
    let mut natural = one.clone();
    natural.places[1].ty = super::super::prelude("Natural");
    distinct(&fixture, Step::default(one), Step::default(natural));
}

#[test]
fn probe_memo_keys_the_earlier_slots() {
    let fixture = Fixture::new();
    let one = fixture.member("m", "one");
    let mut naturals = one.clone();
    naturals.places[0].ty = Type::named(
        Origin::Prelude,
        "Vec",
        vec![super::super::prelude("Natural")],
    );
    distinct(&fixture, Step::default(one), Step::default(naturals));
}

#[test]
fn probe_memo_keys_the_reserved_variables() {
    let fixture = Fixture::new();
    let one = fixture.member("m", "one");
    // Same slots, but `two`'s two binders are reserved first.
    let mut binders = one.clone();
    binders.member.declaration = fixture.member("m", "two").member.declaration;
    distinct(&fixture, Step::default(one), Step::default(binders));
}

#[test]
fn probe_memo_keys_the_origin() {
    let fixture = Fixture::new();
    distinct(
        &fixture,
        Step::default(fixture.member("m", "one")),
        Step::default(fixture.member("n", "one")),
    );
}

#[test]
fn probe_memo_keys_the_spots() {
    let fixture = Fixture::new();
    let first = Step::predicate(fixture.positive());
    // A predicate's self slot sits at its first spot.
    let mut second = Step::predicate(fixture.positive());
    second.spots[0].1 = Span { start: 1, end: 2 };
    distinct(&fixture, first, second);
}

#[test]
fn probe_memo_keys_the_owner() {
    let fixture = Fixture::new();
    let first = Step::predicate(fixture.positive());
    // `self > 0` does not check when self is a `Bool`.
    let mut boolean = fixture.positive();
    boolean.shape.ty = super::super::prelude("Bool");
    distinct(&fixture, first, Step::predicate(boolean));
}

#[test]
fn probe_memo_keys_the_predicate_flag() {
    let fixture = Fixture::new();
    let positive = fixture.positive();
    // The same expression as a plain `Bool` default with the same owner
    // has no self slot.
    let mut plain = fixture.member("m", "small");
    plain.member.owner = Some(positive.shape.ty.clone());
    plain.places = vec![crate::typed::contract::Place {
        place: crate::typed::plan::Place::Result,
        ty: super::super::prelude("Bool"),
        default: Some(positive.predicates[0].clone()),
    }];
    distinct(&fixture, Step::predicate(positive), Step::default(plain));
}

#[test]
fn probe_memo_hit_replays_the_checked_decisions() {
    let fixture = Fixture::new();
    let one = fixture.member("m", "one");
    let steps = [Step::default(one.clone()), Step::default(one)];
    let fresh = probe_all(&fixture, &steps, true);
    let memo = probe_all(&fixture, &steps, false);
    assert_eq!(memo.2, 1);
    assert_eq!(fresh.0, memo.0);
    assert_eq!(fresh.1, memo.1);
}
