//! Scripts checked through one `Scripts` with a store.

use super::*;
use crate::admit::{
    CheckedMachine, Offer, OfferLimits, Offers, Scripts, Transport,
};
use crate::embed::{Outcome, Reply};
use crate::library::{self, Prepared};
use crate::value::{resource::ResourceDomain, Value};

/// A store that also keeps the kind of each entry it was asked for.
#[derive(Default)]
struct Asked {
    memory: Memory,
    kinds: RefCell<Vec<String>>,
}
impl Store for Asked {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        let kind = name.split(['/', '-']).nth(1).unwrap();
        self.kinds.borrow_mut().push(kind.to_string());
        self.memory.get(name)
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.memory.put(name, bytes);
    }
}
impl Asked {
    /// How often each kind was asked for since the last call.
    fn counts(&self) -> [usize; 3] {
        let kinds = self.kinds.take();
        ["producer", "context", "script"]
            .map(|kind| kinds.iter().filter(|asked| *asked == kind).count())
    }
}

/// `io` with a resource type. No test offers `read`.
fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "io",
            "pub type resource File\npub open: Integer -> File\n\
             pub size: File -> Integer\npub read: () -> Integer",
        )
        .unwrap();
    declarations
}

type Text = (&'static str, Vec<(String, String)>);

fn rows() -> Vec<Text> {
    let geo = |text: &str| vec![("geo".into(), text.into())];
    vec![
        ("1 + 1", vec![]),
        ("[1, 2] | map (n => n + 1)", vec![]),
        // One text with two files.
        ("use geo\ngeo.n", geo("pub n = 7")),
        ("use geo\ngeo.n", geo("pub n = 8")),
        // Wrong scripts, before and after right ones.
        ("missing_name", vec![]),
        ("1 +", vec![]),
        ("use geo\ngeo.n", geo("pub n: Integer = \"a\"")),
        // One that warns.
        ("g = x (y = 0) => x\ng (1, 2)", vec![]),
        // One that holds a resource of the host, and one whose member has
        // no offer.
        ("use io\nf = io.open 5\nio.size f", vec![]),
        ("use io\nio.read ()", vec![]),
        ("2 + 2", vec![]),
    ]
}

fn library(declarations: &Declarations) -> Prepared {
    library::prepare_bound(
        library::path::SOURCES,
        &["std"],
        declarations,
        library::Limits {
            modules: 2,
            source_bytes: usize::MAX,
        },
        &[],
    )
    .unwrap()
}

/// The offers of `open`, which issues a file, and `size`, which reads the
/// number in it.
fn offers(
    declarations: &Declarations,
) -> Rc<Offers<'static, ResourceDomain, Reply>> {
    let checked =
        CheckedDeclarations::check(declarations, &[], Limits::default())
            .unwrap();
    let member = |name: &str| {
        let selector = checked
            .members()
            .iter()
            .position(|source| source.member.name == name)
            .unwrap();
        checked.declaration(selector).unwrap()
    };
    let rows = vec![
        Offer::new(
            member("open"),
            Transport::Value,
            |domain: &mut ResourceDomain, mut call| {
                let [Value::Int(n)] = call.arguments() else {
                    panic!("one Integer");
                };
                let key = Rc::from(&n.to_le_bytes()[..]);
                let ty = call.pending_resource_type().unwrap();
                Reply::Value(Ok(domain.issue(&ty, key)))
            },
        ),
        Offer::new(member("size"), Transport::Value, |_, call| {
            let [Value::Resource(file)] = call.arguments() else {
                panic!("one File");
            };
            let n = i64::from_le_bytes(file.key().try_into().unwrap());
            Reply::Value(Ok(Value::Int(n)))
        }),
    ];
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

/// The report, its run without offers, and its run with those above.
fn seen(report: &Result<CheckedReport, PrepareError>) -> String {
    let declarations = declarations();
    let code = report.as_ref().ok().and_then(CheckedReport::executable);
    let ran = code.map(|code| {
        let limits = RunLimits::default();
        let mut domain = ResourceDomain::new();
        let mut machine =
            CheckedMachine::new(offers(&declarations), Some(1_000_000));
        let mut outcome = machine.run(code, limits)?;
        while let Outcome::Request(_) = outcome {
            let (call, reply) =
                machine.dispatch(&mut domain, limits)?.into_parts();
            outcome = machine.reply(&call, reply, limits)?;
        }
        Ok::<_, crate::admit::RunError>((
            format!("{outcome:?}"),
            machine.charged(),
        ))
    });
    format!("{} {ran:?}", summary(&declarations, report))
}

/// One host of the tests: its declarations, with a library or without.
struct Host(Option<Prepared>);

impl Host {
    /// Each script by itself, its entries put into `store`.
    fn alone(
        &self,
        (source, files): &Text,
        limits: ProducerLimits,
        store: Option<&Memory>,
    ) -> Result<CheckedReport, PrepareError> {
        let options = crate::check::Options::default();
        let files = files.clone();
        let bounds = Limits::default();
        let own = declarations();
        match (&self.0, store) {
            (None, None) => Executable::check_script(
                source, "main", files, &own, options, bounds, limits,
            ),
            (None, Some(store)) => Executable::check_script_cached(
                source, "main", files, &own, options, bounds, limits, store,
            ),
            (Some(prepared), None) => Executable::check_prepared_script(
                source, "main", files, prepared, options, bounds, limits,
            ),
            (Some(prepared), Some(store)) => {
                Executable::check_prepared_script_cached(
                    source, "main", files, prepared, options, bounds, limits,
                    store,
                )
            }
        }
    }

    fn boot(
        &self,
        limits: ProducerLimits,
        store: &Rc<Asked>,
    ) -> Result<Scripts, PrepareError> {
        let store = Rc::clone(store) as Rc<dyn Store>;
        self.0.as_ref().map_or_else(
            || {
                Scripts::with_store(
                    declarations(),
                    Limits::default(),
                    limits,
                    Rc::clone(&store),
                )
            },
            |prepared| {
                Scripts::with_prepared_store(
                    prepared.clone(),
                    Limits::default(),
                    limits,
                    Rc::clone(&store),
                )
            },
        )
    }

    /// Every script through one new value, which is dropped before the
    /// reports are read.
    fn all(
        &self,
        rows: &[Text],
        store: &Rc<Asked>,
    ) -> Vec<Result<CheckedReport, PrepareError>> {
        let scripts = self.boot(ProducerLimits::default(), store).unwrap();
        rows.iter().map(|row| through(&scripts, row)).collect()
    }
}

fn through(
    scripts: &Scripts,
    (source, files): &Text,
) -> Result<CheckedReport, PrepareError> {
    let options = crate::check::Options::default();
    scripts.check(source, "main", files.clone(), options)
}

#[test]
fn scripts_with_a_store_give_what_each_gives_alone() {
    let library = library(&declarations());
    let path = "use std.path\npath.parse \"a/b\"";
    for host in [Host(None), Host(Some(library))] {
        let mut rows = rows();
        rows.push((path, vec![]));
        let limits = ProducerLimits::default();
        let fresh = |row: &Text| seen(&host.alone(row, limits, None));
        let mut expected: Vec<_> = rows.iter().map(fresh).collect();
        let alone = Memory::default();
        for row in &rows {
            host.alone(row, limits, Some(&alone)).unwrap();
        }
        let store = Rc::new(Asked::default());
        for boot in ["first", "second", "backward"] {
            if boot == "backward" {
                rows.reverse();
                expected.reverse();
            }
            let reports = host.all(&rows, &store);
            for ((report, expected), row) in
                reports.iter().zip(&expected).zip(&rows)
            {
                assert_eq!(&seen(report), expected, "{boot}: {}", row.0);
            }
            assert!(
                store.memory.snapshot() == alone.snapshot(),
                "{boot}: entries other than those of each script alone"
            );
        }
    }
}

#[test]
fn fifty_scripts_decode_the_prelude_and_the_declarations_once() {
    let host = Host(None);
    let rows: Vec<Text> = (0..50)
        .map(|n| (&*format!("{n} + 1").leak(), vec![]))
        .collect();
    let store = Rc::new(Asked::default());
    host.all(&rows, &store);
    store.counts();
    // The Prelude, the declarations and each script are put once.
    assert_eq!(store.memory.puts.get(), 1 + 1 + 50);
    for report in host.all(&rows, &store) {
        assert!(report.unwrap().executable().is_some());
    }
    assert_eq!(store.counts(), [1, 1, 50]);
    assert_eq!(store.memory.puts.get(), 52, "nothing was checked");
}

/// A script read from the store belongs to a producer of its own, over the
/// one Prelude and the one check of the declarations.
#[test]
fn each_script_from_the_store_has_its_own_producer() {
    let host = Host(None);
    let rows = [("1", vec![]), ("2", vec![]), ("3", vec![])];
    let store = Rc::new(Asked::default());
    host.all(&rows, &store);
    let codes: Vec<_> = host
        .all(&rows, &store)
        .into_iter()
        .map(|report| report.unwrap().into_executable().unwrap())
        .collect();
    for (n, code) in codes.iter().enumerate() {
        let meter = Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
        let latest = code.0.owner.latest(&meter).unwrap().unwrap();
        assert!(Rc::ptr_eq(&latest, &code.0.catalog), "script {n}");
        let other = &codes[(n + 1) % 3].0;
        assert!(!Rc::ptr_eq(&code.0.owner, &other.owner));
        assert!(Rc::ptr_eq(
            &code.0.owner.intrinsics,
            &other.owner.intrinsics
        ));
        assert!(Rc::ptr_eq(
            &code.0.catalog.checked_declarations,
            &other.catalog.checked_declarations
        ));
    }
}

/// Entries that are gone, damaged, or of another script or another host.
#[test]
fn an_entry_that_does_not_fit_is_checked_again_among_others() {
    let host = Host(None);
    let geo = |text: &str| vec![("geo".into(), text.into())];
    let rows = [
        ("1 + 1", vec![]),
        ("use geo\ngeo.n", geo("pub n = 7")),
        ("use geo\ngeo.n", geo("pub n = 8")),
    ];
    let seen = |report: &_| summary(&declarations(), report);
    let expected: Vec<_> = rows
        .iter()
        .map(|row| seen(&host.alone(row, ProducerLimits::default(), None)))
        .collect();
    let store = Rc::new(Asked::default());
    host.all(&rows, &store);
    // The entries of the same scripts over other declarations.
    let foreign = Memory::default();
    for (source, files) in &rows {
        let script = Script {
            name: "main",
            source,
            files: files.clone(),
        };
        let limits = ProducerLimits::default();
        check(&resource_declarations(), &script, limits, Some(&foreign))
            .unwrap();
    }
    let good = store.memory.snapshot();
    assert_eq!(good.len(), 1 + 3 + 3);
    for (name, bytes) in &good {
        let kind = |name: &str| String::from(name.split('-').next().unwrap());
        let mut flipped = bytes.clone();
        flipped[bytes.len() / 2] ^= 1;
        let mut bad = vec![None, Some(flipped)];
        bad.extend(
            good.iter()
                .filter(|(other, _)| *other != name)
                .chain(&foreign.snapshot())
                .filter(|(other, _)| kind(other) == kind(name))
                .map(|(_, bytes)| Some(bytes.clone())),
        );
        for (n, bytes) in bad.into_iter().enumerate() {
            store.memory.entries.borrow_mut().remove(name);
            if let Some(bytes) = bytes {
                store.memory.put(name, &bytes);
            }
            let reports = host.all(&rows, &store);
            for (report, expected) in reports.iter().zip(&expected) {
                assert_eq!(&seen(report), expected, "{name}, case {n}");
            }
            assert!(store.memory.snapshot() == good, "{name}, case {n}");
        }
    }
}

/// No check puts a producer into which a script was published. With one in
/// the store the scripts are checked again.
#[test]
fn a_producer_entry_that_holds_a_catalog_gives_no_script() {
    let host = Host(None);
    let row = ("1 + 1", vec![]);
    let expected = seen(&host.alone(&row, ProducerLimits::default(), None));
    let store = Rc::new(Asked::default());
    host.all(core::slice::from_ref(&row), &store);
    let good = store.memory.snapshot();
    let code = host
        .alone(&row, ProducerLimits::default(), None)
        .unwrap()
        .into_executable()
        .unwrap();
    let script = Script {
        name: "main",
        source: row.0,
        files: vec![],
    };
    keys(&declarations(), &script)
        .put_producer(
            &store.memory,
            &code.0.owner,
            crate::admit::Charges::default(),
        )
        .unwrap();
    assert_ne!(store.memory.snapshot(), good);
    let reports = host.all(&[row], &store);
    assert_eq!(seen(&reports[0]), expected);
    assert!(store.memory.snapshot() == good, "put again");
}

/// Limits are those of a check without a store: at what a script needs it
/// is read, one below it is refused with the bound a fresh check names.
#[test]
fn limits_refuse_a_stored_script_as_they_refuse_a_fresh_one() {
    let host = Host(None);
    let row = ("[1, 2] | map (n => n + 1)", vec![]);
    let limits = ProducerLimits::default();
    let store = Rc::new(Asked::default());
    host.all(core::slice::from_ref(&row), &store);
    let script = Script {
        name: "main",
        source: row.0,
        files: vec![],
    };
    let decoded = keys(&declarations(), &script).load(&store.memory).unwrap();
    let mut results = [0, 0];
    for needed in [decoded.producer_totals, decoded.code.charges] {
        for less in [0, 1] {
            for limits in [
                ProducerLimits {
                    nodes: needed.nodes - less,
                    ..limits
                },
                ProducerLimits {
                    edges: needed.edges - less,
                    ..limits
                },
                ProducerLimits {
                    work: needed.work - less as u64,
                    ..limits
                },
            ] {
                let expected = seen(&host.alone(&row, limits, None));
                let puts = store.memory.puts.get();
                let made = host.boot(limits, &store);
                let without =
                    Scripts::new(declarations(), Limits::default(), limits);
                let refused =
                    |made: &Result<Scripts, _>| made.as_ref().err().cloned();
                assert_eq!(refused(&made), refused(&without), "{limits:?}");
                let got = made.and_then(|scripts| through(&scripts, &row));
                assert_eq!(seen(&got), expected, "{limits:?}");
                results[usize::from(got.is_ok())] += 1;
                if got.is_ok() {
                    assert_eq!(store.memory.puts.get(), puts, "read");
                }
            }
        }
    }
    assert!(results[0] >= 6 && results[1] > 0, "{results:?}");
}
