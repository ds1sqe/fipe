extern crate std;
use super::*;
use crate::admission::TransferLimits;
use crate::meter::transfer::TransferMeter;

#[test]
fn deep_default_metadata_copies_and_drops_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut source = DefaultValue::Type(Type::Unit);
            for _ in 0..10_000 {
                source = DefaultValue::Array {
                    ty: Type::Unit,
                    element: Box::new(source),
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
            assert_eq!(frozen.0.len(), 10_001);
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
            let restored = Owner::new(
                DefaultValue::thaw(&mut frozen, &mut input).unwrap(),
            );
            let mut cursor = restored.get();
            let mut count = 1;
            while let DefaultValue::Array { element, .. } = cursor {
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
