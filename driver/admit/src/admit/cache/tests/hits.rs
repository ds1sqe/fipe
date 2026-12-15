//! Cache hits and cold fallback under tighter producer limits.

use super::*;

// The least fuel with which the run finishes with a value.
fn fuel(declarations: &Declarations, executable: &Executable) -> u64 {
    let done = |fuel| {
        matches!(
            run(declarations, executable, fuel),
            Ok(crate::embed::Outcome::Done(Ok(_)))
        )
    };
    let (mut low, mut high) = (0, 1_000_000);
    assert!(done(high));
    while low < high {
        let middle = low + (high - low) / 2;
        if done(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

fn set(limits: &mut ProducerLimits, counter: usize, value: u64) {
    let value_size = usize::try_from(value).unwrap();
    match counter {
        0 => limits.nodes = value_size,
        1 => limits.edges = value_size,
        2 => limits.members = value_size,
        _ => limits.work = value,
    }
}
fn counters(charges: crate::admit::Charges) -> [u64; 4] {
    [
        charges.nodes as u64,
        charges.edges as u64,
        charges.members as u64,
        charges.work,
    ]
}

#[test]
fn hit_equals_cold_and_misfit_falls_back() {
    let declarations = resource_declarations();
    for script in scripts() {
        let name = script.name;
        let plain =
            check(&declarations, &script, ProducerLimits::default(), None);
        let expected = summary(&declarations, &plain);
        let plain = plain.unwrap().into_executable().unwrap();
        let store = Memory::default();
        let cold = check(
            &declarations,
            &script,
            ProducerLimits::default(),
            Some(&store),
        );
        assert_eq!(summary(&declarations, &cold), expected, "{name} cold");
        assert_eq!(store.puts.get(), 3, "{name}: three entries");
        let hit = check(
            &declarations,
            &script,
            ProducerLimits::default(),
            Some(&store),
        );
        assert_eq!(store.puts.get(), 3, "{name}: a hit puts nothing");
        assert_eq!(summary(&declarations, &hit), expected, "{name} hit");
        let hit = hit.unwrap().into_executable().unwrap();
        // The hit is a real decode, not a fallback with equal results.
        let decoded = keys(&declarations, &script).load(&store).unwrap();
        let producer = counters(decoded.producer_totals);
        Executable::cached(decoded, script.source, ProducerLimits::default())
            .unwrap();
        assert_eq!(hit.2, plain.2, "{name} ingress");
        assert_eq!(
            fuel(&declarations, &hit),
            fuel(&declarations, &plain),
            "{name} fuel"
        );
        if name == "hello" {
            // Without its ingress evidence the hit would cost more fuel.
            assert_eq!(
                plain.2.map(|proof| proof.ingress),
                Some(crate::hir::Ingress::Ordinary)
            );
            let bare =
                Executable(Rc::clone(&hit.0), hit.1.clone(), None, hit.3);
            assert!(fuel(&declarations, &bare) > fuel(&declarations, &plain));
        }
        if name != "hello" {
            continue;
        }
        // Each producer limit at either phase's total admits the hit; one
        // less makes the cold check refuse, and the hit is dropped for it.
        let script_totals = counters(plain.preparation_charges());
        for counter in 0..4 {
            for total in [producer[counter], script_totals[counter]] {
                for limit in [Some(total), total.checked_sub(1)] {
                    let Some(limit) = limit else { continue };
                    let mut limits = ProducerLimits::default();
                    set(&mut limits, counter, limit);
                    let fits =
                        limit >= producer[counter].max(script_totals[counter]);
                    let expected = summary(
                        &declarations,
                        &check(&declarations, &script, limits, None),
                    );
                    let direct = keys(&declarations, &script)
                        .load(&store)
                        .and_then(|decoded| {
                            Executable::cached(decoded, script.source, limits)
                        });
                    assert_eq!(
                        direct.err(),
                        (!fits).then_some(Miss::Misfit),
                        "{name} counter {counter} limit {limit}"
                    );
                    let got =
                        check(&declarations, &script, limits, Some(&store));
                    assert_eq!(
                        summary(&declarations, &got),
                        expected,
                        "{name} counter {counter} limit {limit}"
                    );
                    assert_eq!(got.is_ok(), fits);
                }
            }
        }
    }
}
