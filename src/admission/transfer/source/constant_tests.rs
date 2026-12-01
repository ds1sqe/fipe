extern crate std;
use super::super::Owner;
use super::*;
use crate::admission::TransferLimits;
use crate::meter::transfer::TransferMeter;

#[test]
fn prepared_constant_tree_rejects_an_unreferenced_node() {
    let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
    let mut input = Import {
        meter: &mut meter,
        locals: Vec::new(),
        depth: 0,
        moving: false,
    };
    let mut frozen = Frozen(alloc::vec![Node::Unit, Node::Unit]);
    assert!(matches!(
        Constant::thaw(&mut frozen, &mut input),
        Err(crate::admission::TransferError::InvalidPacket { .. })
    ));
}

#[test]
fn deep_prepared_constants_copy_and_drop_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut source = Constant::Unit;
            for _ in 0..10_000 {
                source = Constant::Tuple(alloc::vec![source]);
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
            let mut meter = TransferMeter::new(limits).unwrap();
            let mut input = Import {
                meter: &mut meter,
                locals: Vec::new(),
                depth: 0,
                moving: false,
            };
            let restored =
                Owner::new(Constant::thaw(&mut frozen, &mut input).unwrap());
            let mut cursor = restored.get();
            let mut count = 1;
            while let Constant::Tuple(parts) = cursor {
                assert_eq!(parts.len(), 1);
                cursor = &parts[0];
                count += 1;
            }
            assert_eq!(count, 10_001);
            drop(restored);
            let less = TransferLimits {
                depth: 10_000,
                ..limits
            };
            let mut meter = TransferMeter::new(less).unwrap();
            let mut out = Export::new(&mut meter);
            assert!(matches!(
                source.get().freeze(&mut out),
                Err(crate::admission::TransferError::LimitExceeded {
                    bound: crate::admission::TransferBound::Depth,
                    ..
                })
            ));
            let mut meter = TransferMeter::new(less).unwrap();
            let mut input = Import {
                meter: &mut meter,
                locals: Vec::new(),
                depth: 0,
                moving: false,
            };
            assert!(matches!(
                Constant::thaw(&mut frozen, &mut input),
                Err(crate::admission::TransferError::LimitExceeded {
                    bound: crate::admission::TransferBound::Depth,
                    ..
                })
            ));
            drop(frozen);
            drop(source);
        })
        .unwrap()
        .join()
        .unwrap();
}
