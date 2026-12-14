//! The copies of `src/ops/` against their sources: each source's hash
//! equals the one `COPIED.md` records, so a change of the VM fails here
//! until its copy is reviewed and the ledger re-blessed with
//! `FIPE_BLESS=1`.
use std::path::Path;

/// FNV-1a, 64 bits, as `codec::fnv`; the test cannot link the runtime,
/// whose `main` is the executable's.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Each copied source, by its repository path.
const SOURCES: &[(&str, &str)] = &[
    (
        "backend/vm/src/vm.rs",
        include_str!("../../../backend/vm/src/vm.rs"),
    ),
    (
        "program/mir/src/mir/dispatch.rs",
        include_str!("../../../program/mir/src/mir/dispatch.rs"),
    ),
    (
        "program/hir/src/hir/owned.rs",
        include_str!("../../../program/hir/src/hir/owned.rs"),
    ),
    (
        "program/value/src/value/current.rs",
        include_str!("../../../program/value/src/value/current.rs"),
    ),
    (
        "program/value/src/value/resource.rs",
        include_str!("../../../program/value/src/value/resource.rs"),
    ),
    (
        "program/value/src/value/typework.rs",
        include_str!("../../../program/value/src/value/typework.rs"),
    ),
    (
        "backend/vm/src/vm/assign.rs",
        include_str!("../../../backend/vm/src/vm/assign.rs"),
    ),
    (
        "backend/vm/src/vm/budget.rs",
        include_str!("../../../backend/vm/src/vm/budget.rs"),
    ),
    (
        "backend/vm/src/vm/calls.rs",
        include_str!("../../../backend/vm/src/vm/calls.rs"),
    ),
    (
        "backend/vm/src/vm/calls/rows.rs",
        include_str!("../../../backend/vm/src/vm/calls/rows.rs"),
    ),
    (
        "backend/vm/src/vm/calls/values.rs",
        include_str!("../../../backend/vm/src/vm/calls/values.rs"),
    ),
    (
        "backend/vm/src/vm/casts.rs",
        include_str!("../../../backend/vm/src/vm/casts.rs"),
    ),
    (
        "backend/vm/src/vm/defaults.rs",
        include_str!("../../../backend/vm/src/vm/defaults.rs"),
    ),
    (
        "backend/vm/src/vm/dispatch.rs",
        include_str!("../../../backend/vm/src/vm/dispatch.rs"),
    ),
    (
        "backend/vm/src/vm/drive.rs",
        include_str!("../../../backend/vm/src/vm/drive.rs"),
    ),
    (
        "backend/vm/src/vm/entries.rs",
        include_str!("../../../backend/vm/src/vm/entries.rs"),
    ),
    (
        "backend/vm/src/vm/fits.rs",
        include_str!("../../../backend/vm/src/vm/fits.rs"),
    ),
    (
        "backend/vm/src/vm/frames.rs",
        include_str!("../../../backend/vm/src/vm/frames.rs"),
    ),
    (
        "backend/vm/src/vm/globals.rs",
        include_str!("../../../backend/vm/src/vm/globals.rs"),
    ),
    (
        "backend/vm/src/vm/immediate.rs",
        include_str!("../../../backend/vm/src/vm/immediate.rs"),
    ),
    (
        "backend/vm/src/vm/immediate/construction.rs",
        include_str!("../../../backend/vm/src/vm/immediate/construction.rs"),
    ),
    (
        "backend/vm/src/vm/immediate/members.rs",
        include_str!("../../../backend/vm/src/vm/immediate/members.rs"),
    ),
    (
        "backend/vm/src/vm/immediate/numbers.rs",
        include_str!("../../../backend/vm/src/vm/immediate/numbers.rs"),
    ),
    (
        "backend/vm/src/vm/immediate/outcomes.rs",
        include_str!("../../../backend/vm/src/vm/immediate/outcomes.rs"),
    ),
    (
        "backend/vm/src/vm/immediate/sequences.rs",
        include_str!("../../../backend/vm/src/vm/immediate/sequences.rs"),
    ),
    (
        "backend/vm/src/vm/immediate/strings.rs",
        include_str!("../../../backend/vm/src/vm/immediate/strings.rs"),
    ),
    (
        "backend/vm/src/vm/natives.rs",
        include_str!("../../../backend/vm/src/vm/natives.rs"),
    ),
    (
        "backend/vm/src/vm/order.rs",
        include_str!("../../../backend/vm/src/vm/order.rs"),
    ),
    (
        "backend/vm/src/vm/pending.rs",
        include_str!("../../../backend/vm/src/vm/pending.rs"),
    ),
    (
        "backend/vm/src/vm/pending/sum.rs",
        include_str!("../../../backend/vm/src/vm/pending/sum.rs"),
    ),
    (
        "backend/vm/src/vm/pending/invoke.rs",
        include_str!("../../../backend/vm/src/vm/pending/invoke.rs"),
    ),
    (
        "backend/vm/src/vm/predicates.rs",
        include_str!("../../../backend/vm/src/vm/predicates.rs"),
    ),
    (
        "backend/vm/src/vm/resource.rs",
        include_str!("../../../backend/vm/src/vm/resource.rs"),
    ),
    (
        "backend/vm/src/vm/resource/capture.rs",
        include_str!("../../../backend/vm/src/vm/resource/capture.rs"),
    ),
    (
        "backend/vm/src/vm/resource/fits.rs",
        include_str!("../../../backend/vm/src/vm/resource/fits.rs"),
    ),
    (
        "backend/vm/src/vm/resource/matches.rs",
        include_str!("../../../backend/vm/src/vm/resource/matches.rs"),
    ),
    (
        "backend/vm/src/vm/step.rs",
        include_str!("../../../backend/vm/src/vm/step.rs"),
    ),
    (
        "backend/vm/src/vm/walk.rs",
        include_str!("../../../backend/vm/src/vm/walk.rs"),
    ),
];

/// The ledger's rows: copy, source and recorded hash.
fn rows(ledger: &str) -> Vec<(String, String, String)> {
    ledger
        .lines()
        .filter_map(|line| {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let code = |cell: &str| {
                let inner = cell.strip_prefix('`')?.strip_suffix('`')?;
                Some(inner.to_owned())
            };
            match cells.as_slice() {
                ["", copy, source, hash, _, ""] => {
                    Some((code(copy)?, code(source)?, code(hash)?))
                }
                _ => None,
            }
        })
        .collect()
}

fn hash(source: &str) -> String {
    let text = SOURCES
        .iter()
        .find(|(path, _)| *path == source)
        .unwrap_or_else(|| panic!("{source} is not in SOURCES"))
        .1;
    format!("{:016x}", fnv(text.as_bytes()))
}

#[test]
fn every_copied_source_has_the_hash_its_copy_was_reviewed_at() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("COPIED.md");
    let ledger = std::fs::read_to_string(&path).unwrap();
    let rows = rows(&ledger);
    assert!(!rows.is_empty(), "COPIED.md has no rows");
    if std::env::var_os("FIPE_BLESS").is_some() {
        let mut blessed = ledger;
        for (_, source, recorded) in &rows {
            blessed = blessed.replace(
                &format!("| `{source}` | `{recorded}` |"),
                &format!("| `{source}` | `{}` |", hash(source)),
            );
        }
        std::fs::write(&path, blessed).unwrap();
        return;
    }
    let changed: Vec<String> = rows
        .iter()
        .filter(|(_, source, recorded)| hash(source) != *recorded)
        .map(|(copy, source, _)| {
            format!("{source} changed: review {copy}, then re-bless")
        })
        .collect();
    assert!(changed.is_empty(), "{}", changed.join("\n"));
    for (source, _) in SOURCES {
        assert!(
            rows.iter().any(|(_, listed, _)| listed == source),
            "{source} has no row in COPIED.md"
        );
    }
    for (copy, _, _) in &rows {
        let copy = Path::new(env!("CARGO_MANIFEST_DIR")).join(copy);
        assert!(copy.exists(), "{} is not a file", copy.display());
    }
}
