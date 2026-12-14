use super::checked_session::CheckedSession;
use crate::admit::{Limits, ProducerLimits};
use crate::check;
use crate::embed::Outcome;
use crate::hir;
#[test]
fn independent_source_binders_remain_distinct_when_instantiated_equally() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type Pair<A, B> { pub left: A, pub right: B }\nimpl Pair<a, b> { pub stamp: (self: Self) -> Integer }\npub pair: a -> b -> (a * b)").unwrap();
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) = checked.line("use host\np: host.Pair<Integer, Integer> = host.Pair 1 2\nhost.pair 1 2\np.stamp") else { panic!("genuine equal-instantiation source") };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let requirements = (code.program.host_contracts.as_deref().unwrap()
        as &dyn core::any::Any)
        .downcast_ref::<crate::capture::Requirements>()
        .unwrap();
    let tables = code.program.tables.borrow();
    for name in ["pair", "stamp"] {
        assert!(requirements.uses().iter().any(|usage| {
            let source = &requirements.sources()[usage.source];
            source.member.name == name && source.scheme.variables.len() == 2 && usage.lowered_meanings.len() == 2 && usage.lowered_meanings.iter().all(|ty| matches!(ty, hir::Type::Meaning { index, arguments } if tables.meanings[*index].label == "Integer" && arguments.is_empty()))
        }), "both original {name} binders must survive equal actual types");
    }
}
