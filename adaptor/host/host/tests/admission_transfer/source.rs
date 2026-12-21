//! Reconstruction of checked source and source payload boundaries.

use super::*;

#[test]
fn callable_packet_reconstructs_checked_source_on_another_thread() {
    let mut source = session();
    let code = code(
        &mut source,
        "identity: Integer -> Integer = n => n\nidentity",
    );
    let mut machine = CheckedMachine::new(offers(), None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    std::thread::spawn(move || {
        let (machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            offers(),
            None,
            limits,
        ));
        let copied = machine.export(&root, limits).unwrap();
        assert_eq!(copied.charges().bytes, charges.bytes);
        assert_eq!(copied.charges().payload, charges.payload);
    })
    .join()
    .unwrap();
}

#[test]
fn source_carrying_payload_has_exact_boundaries() {
    for (text, payload) in [
        ("f = n => n + 1\nf", 35_631_813),
        ("f = u => \"text\"\nf", 35_624_432),
        (
            "type P: Show { n: Integer }\ng: () -> String = u => (P 1).show\ng",
            35_627_891,
        ),
    ] {
        let mut source = session();
        let code = code(&mut source, text);
        let mut machine = CheckedMachine::new(offers(), None);
        let _ = machine.run(&code, RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let packet = machine.export(&root, TransferLimits::default()).unwrap();
        assert_eq!(packet.charges().payload, payload, "{text}");
        let exact = TransferLimits {
            payload,
            ..TransferLimits::default()
        };
        let short = TransferLimits {
            payload: payload - 1,
            ..exact
        };
        assert!(machine.export(&root, exact).is_ok());
        assert!(matches!(
            machine.export(&root, short),
            Err(TransferError::LimitExceeded {
                bound: TransferBound::Payload,
                ..
            })
        ));
        let packet = match CheckedMachine::import(packet, offers(), None, short)
        {
            Ok(_) => {
                panic!("import must refuse one byte below the exact payload")
            }
            Err(error) => {
                let (packet, error) = error.into_parts();
                assert!(matches!(
                    error,
                    TransferError::LimitExceeded {
                        bound: TransferBound::Payload,
                        ..
                    }
                ));
                packet
            }
        };
        let _ = unwrap_import(CheckedMachine::import(
            packet,
            offers(),
            None,
            exact,
        ));
    }
}
