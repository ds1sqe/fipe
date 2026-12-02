use crate::admission::ProducerLimits;
use crate::{
    meter::RunMeter,
    value::copy::{tables::TableCopy, Copier},
};
use alloc::rc::Rc;

#[test]
fn full_original_tables_copy_seeds_same_nominal_context_after_all_reservations()
{
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub type resource Handle<T>\npub take: () -> (Handle<Integer> * Vec<Handle<String>>)\n").unwrap();
    let module =
        crate::parse::parse(crate::lex::lex("use host\nhost.take ()")).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let original = unit.tables();
    let before = original.resource_cache.len();
    let refused = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits {
            nodes: 0,
            ..ProducerLimits::default()
        })),
    };
    assert!(refused.tables(&original).is_err());
    assert_eq!(original.resource_cache.len(), before);
    let copied = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits::default())),
    }
    .tables(&original)
    .unwrap();
    assert_eq!(copied, *original);
    assert_eq!(original.resource_cache.len(), original.meanings.len());
    for index in 0..original.meanings.len() {
        assert!(Rc::ptr_eq(
            &original.resource_cache.stamp(index),
            &copied.resource_cache.stamp(index)
        ));
    }
    #[allow(
        clippy::redundant_clone,
        reason = "a cache clone mints fresh stamps; the clone is what this test checks"
    )]
    let fresh = copied.clone();
    assert!(!Rc::ptr_eq(
        &original.resource_cache.stamp(0),
        &fresh.resource_cache.stamp(0)
    ));
    drop(fresh);
    drop(TableCopy(copied));
}
