//! Fallback for stale, swapped, corrupt and foreign cache entries.

use super::*;

/// An edit of a stored entry, given the length of its header.
type Corrupt = fn(&mut Vec<u8>, usize);
/// The inputs of a script check's keys.
type Input<'a> = (
    &'a Declarations,
    Vec<(String, String)>,
    &'a str,
    &'a str,
    crate::check::Options,
    Limits,
);
type Change = fn(&mut Input<'_>);

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one walk over every way an entry can be wrong"
)]
fn corrupt_stale_and_swapped_entries_check_cold() {
    let declarations = resource_declarations();
    let [hello, _, warnings] = <[Script; 3]>::try_from(scripts()).ok().unwrap();
    let limits = ProducerLimits::default();
    let expected =
        summary(&declarations, &check(&declarations, &hello, limits, None));
    let store = Memory::default();
    check(&declarations, &hello, limits, Some(&store)).unwrap();
    let good = store.snapshot();
    let keys = keys(&declarations, &hello);
    let names = [Kind::Producer, Kind::Context, Kind::Script]
        .map(|kind| keys.name(kind));
    // Header: magic 8, format 8, kind 1, build 32, key 32, base count 1,
    // then 8 per base, payload length 8 and payload checksum 8.
    let header = |bases: usize| 82 + 8 * bases + 16;
    let corruptions: [(&str, Corrupt, Miss); 11] = [
        ("empty", |bytes, _| bytes.clear(), Miss::Header),
        ("cut header", |bytes, _| bytes.truncate(40), Miss::Header),
        ("magic", |bytes, _| bytes[0] ^= 1, Miss::Header),
        (
            "format 4",
            |bytes, _| bytes[8..16].copy_from_slice(&4_u64.to_le_bytes()),
            Miss::Format,
        ),
        ("format", |bytes, _| bytes[8] ^= 1, Miss::Format),
        ("kind", |bytes, _| bytes[16] ^= 7, Miss::Kind),
        ("build", |bytes, _| bytes[17] ^= 1, Miss::Build),
        ("key", |bytes, _| bytes[49] ^= 1, Miss::Key),
        (
            "cut payload",
            |bytes, h| bytes.truncate(h + 3),
            Miss::Length,
        ),
        ("oversized", |bytes, _| bytes.push(0), Miss::Length),
        ("payload", |bytes, h| bytes[h + 5] ^= 0x40, Miss::Checksum),
    ];
    let mut cases: Vec<(String, usize, Corrupt, Miss)> = Vec::new();
    for (entry, _) in names.iter().enumerate() {
        for (label, edit, miss) in corruptions.clone() {
            cases.push((String::from(label), entry, edit, miss));
        }
        if entry > 0 {
            // The last base checksum: the entry was encoded over another
            // producer or context entry than the one it is read over.
            cases.push((
                String::from("base"),
                entry,
                |bytes, h| bytes[h - 17] ^= 1,
                Miss::Base,
            ));
        }
    }
    for (label, entry, edit, miss) in cases {
        let case = format!("{label} in {}", names[entry]);
        store.edit(&names[entry], |bytes| edit(bytes, header(entry)));
        assert_eq!(keys.load(&store).err(), Some(miss), "{case}");
        let got = check(&declarations, &hello, limits, Some(&store));
        assert_eq!(summary(&declarations, &got), expected, "{case}");
        // The cold check put every entry back, byte for byte.
        assert!(store.snapshot() == good, "{case}: entries rewritten");
    }
    // A missing entry, and the other script's entries under hello's names.
    store.entries.borrow_mut().remove(&names[1]);
    assert_eq!(keys.load(&store).err(), Some(Miss::Absent));
    check(&declarations, &warnings, limits, Some(&store)).unwrap();
    let other = super::Keys::script(
        &declarations,
        &warnings.files,
        warnings.source,
        warnings.name,
        crate::check::Options::default(),
        Limits::default(),
    );
    let swapped = store.get(&other.name(Kind::Script)).unwrap();
    store.put(&names[1], &good[&names[1]]);
    store.put(&names[2], &swapped);
    assert_eq!(keys.load(&store).err(), Some(Miss::Key));
    let context = good[&names[1]].clone();
    store.put(&names[2], &context);
    assert_eq!(keys.load(&store).err(), Some(Miss::Kind));
    assert_eq!(
        summary(
            &declarations,
            &check(&declarations, &hello, limits, Some(&store))
        ),
        expected
    );
    assert!(store.snapshot()[&names[2]] == good[&names[2]], "rewritten");

    // Stale: every input the cold check reads is in some key, and only in
    // the keys of the entries that depend on it.
    let name_of = |input: &Input<'_>| {
        let keys = super::Keys::script(
            input.0, &input.1, input.2, input.3, input.4, input.5,
        );
        [Kind::Producer, Kind::Context, Kind::Script]
            .map(|kind| keys.name(kind))
    };
    let mut documented = Declarations::new();
    documented
        .module(
            "io",
            "pub type resource File\n## Reads.\npub read: () -> Integer",
        )
        .unwrap();
    let base: Input<'_> = (
        &declarations,
        vec![
            (String::from("a"), String::from("pub x = 1")),
            (String::from("b"), String::from("pub y = 2")),
        ],
        hello.source,
        hello.name,
        crate::check::Options::default(),
        Limits::default(),
    );
    let reference = name_of(&base);
    let context = [false, true, true];
    let script = [false, false, true];
    let all = [true; 3];
    let variants: [(&str, Change, [bool; 3]); 13] = [
        ("no files", |input| input.1.clear(), context),
        ("file order", |input| input.1.swap(0, 1), context),
        ("stem", |input| input.1[0].0 = String::from("c"), context),
        ("file text", |input| input.1[0].1.push(' '), context),
        ("source", |input| input.2 = "1", script),
        ("home", |input| input.3 = "other", script),
        ("strict", |input| input.4.strict = true, script),
        ("budget", |input| input.4.compile_budget = 7, script),
        ("modules", |input| input.5.modules -= 1, all),
        ("members", |input| input.5.members -= 1, all),
        ("nodes", |input| input.5.nodes -= 1, all),
        ("work", |input| input.5.work -= 1, all),
        ("declarations", |_| {}, all),
    ];
    let mut seen = alloc::collections::BTreeSet::new();
    for (label, change, changed) in variants {
        let mut input = base.clone();
        change(&mut input);
        if label == "declarations" {
            input.0 = &documented;
        }
        let names = name_of(&input);
        for kind in 0..3 {
            assert_eq!(
                names[kind] != reference[kind],
                changed[kind],
                "{label}: entry {kind}"
            );
        }
        assert!(seen.insert(names[2].clone()), "{label}");
    }
    let build = sha256::hex(&super::build());
    assert!(names
        .iter()
        .all(|name| name.as_bytes()[..16] == build[..16]));
    let producer = String::from_utf8(sha256::hex(&keys.producer).to_vec());
    assert!(names[0].ends_with(&producer.unwrap()));
}

#[test]
fn foreign_producer_and_catalog_states_are_refused() {
    let declarations = resource_declarations();
    let [hello, ..] = <[Script; 3]>::try_from(scripts()).ok().unwrap();
    let limits = ProducerLimits::default();
    let keys = keys(&declarations, &hello);
    let cold = |owner: &Rc<Producer>| {
        Executable::script_owned(
            owner,
            hello.source,
            hello.name,
            Vec::new(),
            (&declarations, None),
            crate::check::Options::default(),
            Limits::default(),
            limits,
        )
        .unwrap()
        .into_executable()
        .unwrap()
    };
    let side = |executable: &Executable, next_generation| Side {
        totals: executable.0.charges,
        written: executable.1.as_deref().cloned(),
        ingress: executable.2,
        next_generation,
        ..Side::default()
    };
    // A script whose stored next generation does not cover its catalog.
    let store = Memory::default();
    let owner =
        Producer::new(&declarations, None, Limits::default(), limits).unwrap();
    let producing = keys
        .put_producer(&store, &owner, crate::admit::Charges::default())
        .unwrap();
    let executable = cold(&owner);
    keys.put_script(&store, &producing, &executable.0, &side(&executable, 1));
    let decoded = keys.load(&store).unwrap();
    assert_eq!(
        Executable::cached(decoded, hello.source, limits).err(),
        Some(Miss::Catalog)
    );
    // A producer encoded after the script published into it: its entry
    // holds the catalog, so the hit cannot own it as a cold publish does.
    let store = Memory::default();
    check(&declarations, &hello, limits, Some(&store)).unwrap();
    let next_generation = keys.load(&store).unwrap().side.next_generation;
    let owner =
        Producer::new(&declarations, None, Limits::default(), limits).unwrap();
    let executable = cold(&owner);
    let producing = keys
        .put_producer(&store, &owner, crate::admit::Charges::default())
        .unwrap();
    keys.put_script(
        &store,
        &producing,
        &executable.0,
        &side(&executable, next_generation),
    );
    let decoded = keys.load(&store).unwrap();
    assert_eq!(
        Executable::cached(decoded, hello.source, limits).err(),
        Some(Miss::Shared)
    );
    // Staging: a diagnosed script stores only its producer, and a refused
    // producer stores nothing.
    let store = Memory::default();
    let typo = Script {
        name: "typo",
        source: "1 + \"x\"",
        files: Vec::new(),
    };
    let report = check(&declarations, &typo, limits, Some(&store)).unwrap();
    assert!(!report.diagnostics().is_empty());
    assert_eq!(store.puts.get(), 1);
    let store = Memory::default();
    let tight = ProducerLimits { work: 1, ..limits };
    assert!(check(&declarations, &hello, tight, Some(&store)).is_err());
    assert_eq!(store.puts.get(), 0);
}
