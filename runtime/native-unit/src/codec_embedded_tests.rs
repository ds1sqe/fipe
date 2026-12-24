use super::*;
use fipe_host_runner::PrepareProfile;
use std::cell::Cell;

/// A store over `inner` that counts what a check finds, misses and
/// puts.
struct Counting<'a> {
    inner: &'a dyn Store,
    found: Cell<usize>,
    missed: Cell<usize>,
    put: Cell<usize>,
}
impl<'a> Counting<'a> {
    fn new(inner: &'a dyn Store) -> Self {
        Self {
            inner,
            found: Cell::new(0),
            missed: Cell::new(0),
            put: Cell::new(0),
        }
    }
    fn counts(&self) -> (usize, usize, usize) {
        (self.found.get(), self.missed.get(), self.put.get())
    }
}
impl Store for Counting<'_> {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        let got = self.inner.get(name);
        let count = if got.is_some() {
            &self.found
        } else {
            &self.missed
        };
        count.set(count.get() + 1);
        got
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.put.set(self.put.get() + 1);
        self.inner.put(name, bytes);
    }
}

/// `bytes` with one byte flipped inside the payload of the entry
/// whose name holds `kind`, past its header.
fn flipped(bytes: &[u8], kind: &str) -> Vec<u8> {
    let label = format!("/{kind}-");
    let at = bytes
        .windows(label.len())
        .position(|window| window == label.as_bytes())
        .unwrap();
    // The name is 16 hex digits, the label and 64 hex digits; then the
    // entry's length and a header of at most 130 bytes.
    let payload = at + label.len() + 64 + 8 + 130;
    let mut flipped = bytes.to_vec();
    flipped[payload] ^= 0x40;
    flipped
}

fn std_sources() -> Vec<(String, String)> {
    fipe_host::sources()
        .iter()
        .map(|(name, text)| (String::from(*name), String::from(*text)))
        .collect()
}

/// The rebuilt program's fingerprint, profile and sources.
fn shown(rebuilt: &Rebuilt<'_>) -> (u64, SourceProfile, usize) {
    let sources = rebuilt.sources.len();
    (fingerprint(&rebuilt.program), rebuilt.profile, sources)
}

#[test]
fn rebuilding_a_unit_checks_the_stored_number_even_for_the_same_program() {
    let (mut unit, _) = Unit::new_checked("42", vec![], vec![]).unwrap();
    let bytes = unit.encode();
    let original = rebuild(&bytes).unwrap();
    unit.fingerprint ^= 1;
    let changed = unit.encode();
    assert_eq!(bytes[8..], changed[8..]);
    let code = unit.compile_checked().unwrap();
    assert_eq!(
        code.with_native_transport(fingerprint),
        Ok(fingerprint(&original.program))
    );
    assert_eq!(
        rebuild(&changed).err().as_deref(),
        Some("error[NAT014] native.fingerprint: the computed program fingerprint differs from the stored fingerprint")
    );
    assert_eq!(carried_bytes(&changed), Ok(false));
}

#[test]
fn the_envelope_fingerprint_includes_comments_with_the_same_program() {
    let (mut envelope, _) =
        Envelope::new_checked(SourceProfile::None, "42 # a", vec![]).unwrap();
    let original = envelope.encode();
    let rebuilt = rebuild(&original).unwrap();
    let program = fingerprint(&rebuilt.program);
    let expected = "error[NAT014] native.fingerprint: the computed envelope fingerprint differs from the stored fingerprint";

    envelope.fingerprint ^= 1;
    assert_eq!(rebuild(&envelope.encode()).err().as_deref(), Some(expected));
    envelope.fingerprint ^= 1;

    envelope.main = "42 # b".into();
    let code = envelope.compile_checked().unwrap();
    code.with_native_transport(|checked| {
        assert_eq!(checked.bodies, rebuilt.program.bodies);
        assert_eq!(fingerprint(checked), program);
    })
    .unwrap();
    assert_ne!(envelope.seal(program), envelope.fingerprint);
    assert_eq!(rebuild(&envelope.encode()).err().as_deref(), Some(expected));
    assert_eq!(carried_bytes(&envelope.encode()), Ok(false));
    envelope.fingerprint = envelope.seal(program);
    let updated = envelope.encode();
    assert_eq!(fingerprint(&rebuild(&updated).unwrap().program), program);
}

#[test]
fn a_unit_reuses_its_entries_and_a_flipped_entry_checks_cold() {
    let recorded = Recorded::default();
    let main = "f: Integer -> Integer = n => n + 1\nf 2";
    let (unit, _) =
        Unit::new_cached(main, std_sources(), vec![], &recorded).unwrap();
    let bytes = embedded(&unit.encode(), SourceProfile::Legacy, recorded);
    let (inner, Some(entries)) = entries(&bytes).unwrap() else {
        panic!("embedded entries");
    };
    assert_eq!(inner, unit.encode());
    let kinds = ["producer", "context", "script", "interface"];
    assert_eq!(entries.0.len(), 4);
    for kind in kinds {
        let label = format!("/{kind}-");
        assert!(entries.0.keys().any(|name| name.contains(&label)));
    }
    // A hit: every entry is found and nothing is put.
    let counting = Counting::new(&entries);
    let (_, program) = unit.checked(None, Some(&counting)).unwrap();
    assert_eq!(program, unit.fingerprint);
    drop(SourceProfile::Legacy.checked_declarations(Some(&counting)));
    assert_eq!(counting.counts(), (4, 0, 0));
    let cold = rebuild(inner).unwrap();
    assert!(cold.entries.is_none());
    let warm = rebuild(&bytes).unwrap();
    assert!(warm.entries.is_some());
    assert_eq!(shown(&warm), shown(&cold));
    assert_eq!(carried_bytes(&bytes), carried_bytes(inner));
    // A flipped payload byte misses: the check is cold, puts each
    // entry again, which the executable's store drops, and gives the
    // same program.
    let flipped = flipped(&bytes, "script");
    let (_, Some(entries)) = super::entries(&flipped).unwrap() else {
        panic!("embedded entries");
    };
    let counting = Counting::new(&entries);
    let (_, program) = unit.checked(None, Some(&counting)).unwrap();
    assert_eq!(program, unit.fingerprint);
    assert_eq!(counting.counts(), (3, 0, 3));
    assert_eq!(shown(&rebuild(&flipped).unwrap()), shown(&cold));
}

#[test]
fn a_standard_envelope_reuses_its_entries_without_preparing() {
    let recorded = Recorded::default();
    let main = "use std.env\nenv.args ()";
    let (envelope, _) =
        Envelope::new_cached(SourceProfile::Standard, main, vec![], &recorded)
            .unwrap();
    let bytes = embedded(&envelope.encode(), SourceProfile::Standard, recorded);
    let (inner, Some(entries)) = entries(&bytes).unwrap() else {
        panic!("embedded entries");
    };
    assert_eq!(entries.0.len(), 4);
    // The hit returns before the library is prepared.
    let counting = Counting::new(&entries);
    let (_, program) = envelope.checked(None, Some(&counting)).unwrap();
    assert_eq!(envelope.seal(program), envelope.fingerprint);
    drop(SourceProfile::Standard.checked_declarations(Some(&counting)));
    assert_eq!(counting.counts(), (4, 0, 0));
    assert_eq!(
        shown(&rebuild(&bytes).unwrap()),
        shown(&rebuild(inner).unwrap())
    );
}

/// `fipe build` and `fipe run` put the same entries for the same script.
/// The script imports a child, so both key its stem.
#[test]
fn a_build_records_the_entries_a_run_puts() {
    let main = "use self.child\nuse std.path\nchild.n";
    let child = "pub n = 8";
    let dir = std::env::temp_dir()
        .join(format!("fipe-build-entries-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("app")).unwrap();
    let path = dir.join("app.fipe");
    std::fs::write(&path, main).unwrap();
    std::fs::write(dir.join("app/child.fipe"), child).unwrap();
    for profile in [SourceProfile::Standard, SourceProfile::None] {
        let run = Recorded::default();
        fipe_host_runner::load_checked_cached(&path, profile, &run).unwrap();
        let files = vec![("app.child".into(), child.into())];
        let (bytes, _) = Envelope::build(&path, profile, main, files).unwrap();
        let run = embedded(&[], profile, run);
        let [Some(built), Some(run)] =
            [&bytes, &run].map(|bytes| entries(bytes).unwrap().1)
        else {
            panic!("embedded entries");
        };
        assert_eq!(run.0.len(), 4);
        assert!(built.0 == run.0, "{profile:?}: other entries");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_entry_framing_is_refused() {
    let unit = Unit {
        sources: vec![("main".into(), "1".into())],
        files: vec![],
        fingerprint: 0,
    };
    let framed = |entries: &[(&[u8], &[u8])], tail: &[u8]| {
        let mut out = ENTRIES_MAGIC.to_vec();
        bytes(&mut out, &unit.encode());
        number(&mut out, entries.len() as u64);
        for (name, entry) in entries {
            bytes(&mut out, name);
            bytes(&mut out, entry);
        }
        out.extend(tail);
        out
    };
    let good = framed(&[(&b"a"[..], &b"x"[..]), (&b"b"[..], &b"y"[..])], b"");
    let (inner, Some(entries)) = entries(&good).unwrap() else {
        panic!("embedded entries");
    };
    assert_eq!(inner, unit.encode());
    assert_eq!(entries.get("b"), Some(b"y".to_vec()));
    entries.put("c", b"z");
    assert_eq!(entries.get("c"), None);
    for bad in [
        framed(&[(&b"a"[..], &b"x"[..]), (&b"a"[..], &b"y"[..])], b""),
        framed(&[(&b"a"[..], &b"x"[..])], b"\0"),
        framed(&[(&b"\xff"[..], &b"x"[..])], b""),
        good[..good.len() - 1].to_vec(),
        ENTRIES_MAGIC.to_vec(),
    ] {
        assert!(super::entries(&bad).is_err());
        assert!(rebuild(&bad).is_err());
    }
    // A unit whose fingerprint equals the magic is refused, not misread.
    let disguised = Unit {
        fingerprint: u64::from_le_bytes(ENTRIES_MAGIC),
        ..unit
    };
    assert!(rebuild(&disguised.encode()).is_err());
}

#[test]
fn entry_children_resolve_without_cache_entries_and_in_the_standalone_check() {
    let path = std::path::Path::new("dir/app.v1.fipe");
    let main = "use self.child\nchild.n";
    let files = vec![
        ("app.v1.child".into(), "pub n = 8".into()),
        ("other.child".into(), "pub n = 9".into()),
    ];
    for bytes in [
        Unit::build(path, main, vec![], files.clone()).unwrap().0,
        Envelope::build(path, SourceProfile::None, main, files)
            .unwrap()
            .0,
    ] {
        let (inner, _) = entries(&bytes).unwrap();
        let cold = rebuild(inner).unwrap();
        assert_eq!(shown(&cold), shown(&rebuild(&bytes).unwrap()));
        assert!(carried_bytes(inner).is_ok());
    }
}

#[test]
fn a_child_of_an_imported_module_does_not_need_the_entry_stem() {
    let main = "# use self.child\nuse parent\nparent.n";
    let files = vec![
        ("parent".into(), "use self.child\npub n = child.n".into()),
        ("parent.child".into(), "pub n = 8".into()),
    ];
    let recorded = Recorded::default();
    let (unit, _) =
        Unit::new_cached(main, vec![], files.clone(), &recorded).unwrap();
    let expected = embedded(&unit.encode(), SourceProfile::Legacy, recorded);
    let (bytes, _) =
        Unit::build("app.fipe".as_ref(), main, vec![], files).unwrap();
    assert!(
        bytes == expected,
        "the entry stem changed the embedded bytes"
    );
}

#[test]
fn the_second_cache_value_is_read_before_the_repeated_name_is_reported() {
    let name = "key é\tline\ntwo";
    let mut data = ENTRIES_MAGIC.to_vec();
    bytes(&mut data, &[]);
    number(&mut data, 2);
    for _ in 0..2 {
        bytes(&mut data, name.as_bytes());
        bytes(&mut data, b"entry");
    }
    let cause = Error::RepeatedEntry(name.into());
    assert_eq!(entries(&data).err(), Some(cause));
    let expected = "error[NAT008] native.repeated-entry: repeated embedded cache entry 'key é\\tline\\ntwo'";
    assert_eq!(rebuild(&data).err().as_deref(), Some(expected));
    assert_eq!(carried_bytes(&data).err().as_deref(), Some(expected));
    let short = &data[..data.len() - 1];
    assert_eq!(entries(short).err(), Some(Error::Short));
    assert_eq!(
        rebuild(short).err(),
        Some(Error::Short.diagnostic().to_string())
    );
    data.push(1);
    assert_eq!(rebuild(&data).err().as_deref(), Some(expected));
}
