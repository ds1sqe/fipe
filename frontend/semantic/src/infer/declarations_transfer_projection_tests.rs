use super::*;
use crate::codec::{Codec, Reader, Writer};
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::{
    transfer::{TransferError, TransferLimits, TransferMeter},
    RunBound, RunError,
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
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let mut writer = Writer::new();
    built.projections.put(&mut writer);
    let bytes = writer.finish().unwrap();
    let mut reader = Reader::new(&bytes);
    let stored = Vec::<Projection>::get(&mut reader).unwrap();
    assert!(reader.is_empty());
    assert_eq!(stored.len(), 2);
    for (stored, built) in stored.iter().zip(&*built.projections) {
        assert!(stored.atoms.ready.get().is_none(), "decoded eagerly");
        assert!(!built.atoms.get().is_empty());
        assert_eq!(stored.atoms.get(), built.atoms.get());
    }
    // Encoded again, the stored atoms keep their bytes.
    let mut writer = Writer::new();
    stored.put(&mut writer);
    assert_eq!(writer.finish().unwrap(), bytes);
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
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    assert_eq!(checked_declarations.projections.len(), 1);
    let source = &checked_declarations.projections[0];
    let mut measured = TransferMeter::new(TransferLimits::default()).unwrap();
    let copied = source.transfer_copy(&mut measured).unwrap();
    let required = measured.finish().run.nodes;
    let restored = CheckedDeclarations {
        members: Rc::clone(&checked_declarations.members),
        projections: Rc::new(vec![copied]),
        checked: Rc::clone(&checked_declarations.checked),
    };
    restored
        .compatible(&checked_declarations, &[0], Limits::default())
        .unwrap();
    for nodes in [required, required - 1] {
        let mut limits = TransferLimits::default();
        limits.run.nodes = nodes;
        let mut meter = TransferMeter::new(limits).unwrap();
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
