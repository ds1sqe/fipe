extern crate std;
use super::*;
use crate::admission::TransferLimits;
use crate::meter::transfer::TransferMeter;

#[test]
fn deep_saved_facts_copy_and_drop_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut source = Known::default();
            for _ in 0..10_000 {
                source = Known {
                    element: Some(Box::new(source)),
                    ..Known::default()
                };
            }
            let source = Owner::new(source);
            let limits = TransferLimits {
                depth: 10_001,
                ..TransferLimits::default()
            };
            let mut meter = TransferMeter::new(limits).unwrap();
            let mut out = Export::new(&mut meter);
            let mut frozen = source.get().freeze(&mut out).unwrap();
            assert_eq!(frozen.nodes.len(), 10_001);
            let mut short = TransferMeter::new(TransferLimits {
                depth: 10_000,
                ..limits
            })
            .unwrap();
            let mut out = Export::new(&mut short);
            assert!(matches!(
                source.get().freeze(&mut out),
                Err(crate::admission::TransferError::LimitExceeded {
                    bound: crate::admission::TransferBound::Depth,
                    ..
                })
            ));
            let mut meter = TransferMeter::new(limits).unwrap();
            let mut input = Import {
                meter: &mut meter,
                locals: Vec::new(),
                depth: 0,
                moving: false,
            };
            let restored =
                Owner::new(Known::thaw(&mut frozen, &mut input).unwrap());
            let mut cursor = restored.get();
            let mut count = 1;
            while let Some(element) = &cursor.element {
                cursor = element;
                count += 1;
            }
            assert_eq!(count, 10_001);
            drop(restored);
            drop(frozen);
            drop(source);
        })
        .unwrap()
        .join()
        .unwrap();
}
