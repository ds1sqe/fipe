use super::*;
use crate::admission::transfer;
use crate::infer::catalog::Interface;
use crate::meter::{
    error::RunError,
    transfer::{TransferError, TransferLimits},
    RunBound,
};

#[test]
fn stored_atoms_decode_on_first_use_as_they_were_built() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "io",
            "pub good: Integer -> Integer\npub show: Integer -> String",
        )
        .unwrap();
    let built =
        Interface::check(&declarations, &[], Limits::default()).unwrap();
    let side = crate::admission::cache::Side::default();
    let (bytes, _) =
        crate::admission::cache::encode(&Rc::new(built.clone()), &side, None)
            .unwrap();
    let (stored, ..) =
        crate::admission::cache::decode::<Rc<Interface>>(&bytes, None).unwrap();
    assert_eq!(stored.projections.len(), 2);
    for (stored, built) in stored.projections.iter().zip(&*built.projections) {
        assert!(stored.atoms.ready.get().is_none(), "decoded eagerly");
        assert!(!built.atoms.get().is_empty());
        assert_eq!(stored.atoms.get(), built.atoms.get());
    }
    // Encoded again, the stored atoms keep their bytes.
    let (again, _) =
        crate::admission::cache::encode(&stored, &side, None).unwrap();
    assert_eq!(again, bytes);
    // Bytes that do not decode read as no atoms, not a panic.
    let forged = Atoms {
        ready: core::cell::OnceCell::new(),
        stored: vec![3, 0],
    };
    assert!(forged.get().is_empty());
}

#[test]
fn actual_projection_copy_has_exact_bound_and_same_correspondence() {
    let mut declarations = Declarations::new();
    declarations
        .module("io", "pub good: Integer -> Integer")
        .unwrap();
    let interface =
        Interface::check(&declarations, &[], Limits::default()).unwrap();
    assert_eq!(interface.projections.len(), 1);
    let source = &interface.projections[0];
    let mut measured = transfer::new(TransferLimits::default()).unwrap();
    let copied = source.transfer_copy(&mut measured).unwrap();
    let required = measured.finish().run.nodes;
    let restored = Interface {
        members: Rc::clone(&interface.members),
        projections: Rc::new(vec![copied]),
        checked: Rc::clone(&interface.checked),
    };
    restored
        .compatible(&interface, &[0], Limits::default())
        .unwrap();
    for nodes in [required, required - 1] {
        let mut limits = TransferLimits::default();
        limits.run.nodes = nodes;
        let mut meter = transfer::new(limits).unwrap();
        let result = source.transfer_copy(&mut meter);
        if nodes == required {
            assert_eq!(
                result.unwrap().atoms.get().len(),
                source.atoms.get().len()
            );
        } else {
            assert!(matches!(
                result,
                Err(TransferError::Run(RunError::LimitExceeded {
                    bound: RunBound::Nodes,
                    ..
                }))
            ));
        }
    }
}
