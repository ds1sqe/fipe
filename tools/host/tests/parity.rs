//! Parity of the checked path with the legacy one over the Standard-hosted
//! scripts of `Documentation/dogfood` and `Documentation/examples`: each
//! runs through `load` + `Host::run_trusted` and through `load_checked` +
//! `Host::run` in fresh copies of its directory, with the same
//! arguments and input. All 17 scripts must be admitted, write the same
//! bytes, leave the same files and exit alike. With
//! `FIPE_PARITY_TABLE` set, the table is written to that path.
//!
//! Admission of these scripts takes seconds each even optimized, so the
//! smoke is ignored by default: `cargo test --release -p fipe-host
//! --test parity -- --ignored`.
use fipe::admission::RunError;
use fipe_host::{load, load_checked, Host, LoadError, Policy, Refusal};
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Each script: its directory under `Documentation`, name, arguments,
/// input file. The dogfood rows are the dogfood test's.
const SCRIPTS: &[(&str, &str, &[&str], Option<&str>)] = &[
    ("dogfood", "wc", &[], Some("input/poem.txt")),
    ("dogfood", "grep-log", &["ERROR"], Some("input/app.log")),
    ("dogfood", "du", &["input/tree"], None),
    ("dogfood", "csv-sum", &["units"], Some("input/sales.csv")),
    ("dogfood", "config-lint", &[], Some("input/app.conf")),
    ("dogfood", "dedupe", &[], Some("input/fruit.txt")),
    ("dogfood", "todos", &["input/src"], None),
    ("dogfood", "rename-plan", &["input/names"], None),
    ("dogfood", "rm-old", &["input/stale", "315360000"], None),
    ("dogfood", "calc", &[], Some("input/sums.txt")),
    ("examples", "01-files", &[], None),
    ("examples", "02-outcomes", &[], None),
    ("examples", "03-types", &[], None),
    ("examples", "04-text", &[], None),
    ("examples", "05-modules", &[], None),
    ("examples", "geometry", &[], None),
    ("examples", "hello", &[], None),
];

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// `rm-old` reads each entry's age, as the dogfood test dates it.
fn date_stale(dir: &Path) {
    let year = Duration::from_hours(365 * 24);
    let old = SystemTime::UNIX_EPOCH + 31 * year;
    let new = SystemTime::now() + 20 * year;
    for (file, time) in [
        ("old.log", old),
        ("cache/older.tmp", old),
        ("keep.txt", new),
        ("cache/newer.tmp", new),
    ] {
        let file = fs::OpenOptions::new()
            .write(true)
            .open(dir.join("input/stale").join(file))
            .unwrap();
        file.set_modified(time).unwrap();
    }
}

/// A fresh copy of a documentation directory for one run.
fn fresh(group: &str, name: &str, route: &str) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../Documentation")
        .join(group);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("parity")
        .join(format!("{group}-{name}-{route}"));
    let _ = fs::remove_dir_all(&dir);
    copy(&source, &dir);
    if group == "dogfood" {
        date_stale(&dir);
    }
    fs::canonicalize(dir).unwrap()
}

/// Files left behind, keyed by relative path and sorted for comparison.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, kept: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, kept);
            } else {
                kept.push((
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(&path).unwrap(),
                ));
            }
        }
    }
    let mut kept = Vec::new();
    walk(dir, dir, &mut kept);
    kept.sort();
    kept
}

/// What one route wrote: stdout, stderr, exit code and remaining files.
type Ran = (Vec<u8>, Vec<u8>, u8, Vec<(PathBuf, Vec<u8>)>);

fn host(dir: &Path, args: &[&str]) -> Host {
    Host::new(Policy::new(dir, &[]).unwrap())
        .with_args(args.iter().map(|arg| String::from(*arg)).collect())
}

fn input(dir: &Path, file: Option<&str>) -> Vec<u8> {
    file.map_or_else(Vec::new, |file| fs::read(dir.join(file)).unwrap())
}

fn legacy(
    group: &str,
    name: &str,
    args: &[&str],
    file: Option<&str>,
) -> Result<Ran, String> {
    let dir = fresh(group, name, "legacy");
    let script = load(&dir.join(format!("{name}.fipe")))
        .map_err(|error| error.to_string())?;
    let (observation, exit) = host(&dir, args).run_trusted(
        &script,
        &mut &input(&dir, file)[..],
        None,
    );
    Ok((observation.success, observation.error, exit, files(&dir)))
}

/// The checked route: its run, or the refusal and the gate it belongs to.
enum Checked {
    Ran(Ran),
    Refused { error: String, gate: String },
}

fn refusal_gate(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Admission(RunError::Incomplete { .. }) => {
            String::from("gate c: Incomplete")
        }
        Refusal::Admission(error) => format!("admission: {error:?}"),
        other => format!("{other:?}"),
    }
}

#[test]
fn refusal_gate_does_not_guess_a_source_fragment() {
    let refusal = Refusal::Admission(RunError::Incomplete {
        at: fipe::admission::Locator::default(),
    });
    assert_eq!(refusal_gate(&refusal), "gate c: Incomplete");
}

fn checked(
    group: &str,
    name: &str,
    args: &[&str],
    file: Option<&str>,
) -> Checked {
    let dir = fresh(group, name, "checked");
    let path = dir.join(format!("{name}.fipe"));
    let script = match load_checked(&path) {
        Ok(script) => script,
        Err(error @ LoadError::Check(_)) => {
            return Checked::Refused {
                gate: String::from("diagnostic (load)"),
                error: error
                    .to_string()
                    .replace(&format!("{}/", dir.display()), ""),
            }
        }
        Err(error) => {
            return Checked::Refused {
                gate: String::from("load"),
                error: error.to_string(),
            }
        }
    };
    let (ran, exit) =
        host(&dir, args).run(&script, &mut &input(&dir, file)[..], None);
    match ran {
        Ok(observation) => Checked::Ran((
            observation.success,
            observation.error,
            exit,
            files(&dir),
        )),
        Err(refused) => {
            let gate = refusal_gate(&refused.refusal);
            Checked::Refused {
                gate,
                error: String::from_utf8_lossy(&refused.error)
                    .trim_end()
                    .to_owned(),
            }
        }
    }
}

#[test]
#[ignore = "seconds of admission per script; run with --release --ignored"]
fn checked_runs_match_legacy_runs_byte_for_byte() {
    let mut table = String::from(
        "| Script | Legacy exit | Checked | Gate / error |\n| --- | --- | --- | --- |\n",
    );
    let mut mismatches = Vec::new();
    let mut admitted = 0;
    for (group, name, args, file) in SCRIPTS {
        let label = format!("{group}/{name}");
        eprintln!("parity: {label}");
        let legacy = legacy(group, name, args, *file);
        let legacy_exit = legacy.as_ref().map_or_else(
            |error| format!("load error: {error}"),
            |ran| ran.2.to_string(),
        );
        match (checked(group, name, args, *file), &legacy) {
            (Checked::Ran(ran), Ok(expected)) => {
                admitted += 1;
                let same = &ran == expected;
                if !same {
                    mismatches.push(label.clone());
                }
                let verdict = if same {
                    "admitted, byte-identical"
                } else {
                    "admitted, DIFFERS"
                };
                writeln!(
                    table,
                    "| {label} | {legacy_exit} | {verdict} (exit {}) | |",
                    ran.2
                )
                .unwrap();
            }
            (Checked::Ran(_), Err(_)) => {
                mismatches.push(label.clone());
                writeln!(table, "| {label} | {legacy_exit} | admitted, legacy did not load | |").unwrap();
            }
            (Checked::Refused { error, gate }, _) => {
                mismatches.push(label.clone());
                writeln!(
                    table,
                    "| {label} | {legacy_exit} | refused | {gate}; `{}` |",
                    error.replace('\n', " / ").replace('|', "\\|")
                )
                .unwrap();
            }
        }
    }
    if let Some(path) = std::env::var_os("FIPE_PARITY_TABLE") {
        fs::write(path, &table).unwrap();
    }
    println!("{table}");
    assert_eq!(admitted, 17, "expected all 17 scripts admitted\n{table}");
    assert!(
        mismatches.is_empty(),
        "refused or differing scripts: {mismatches:?}\n{table}"
    );
}

/// The Standard header before time was registered: its first five
/// namespaces, without `time_types` and `time_effects`.
fn plain_header() -> fipe::decl::Declarations {
    let mut header = fipe::decl::Declarations::new();
    for &(name, source) in &fipe_host::sources()[..5] {
        if name == "commands" {
            header.commands(source).unwrap();
        } else {
            header.module(name, source).unwrap();
        }
    }
    header
}

#[test]
fn native_transport_of_standard_scripts_with_unused_time() {
    let header = fipe_host::declarations();
    let mut refused = Vec::new();
    for (group, name, _, _) in SCRIPTS {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Documentation")
            .join(group)
            .join(format!("{name}.fipe"));
        let graph = fipe_host::Graph::read(&path).unwrap();
        let (file, main) = graph.entry();
        let code = fipe::check::Standalone::check(
            main,
            &header,
            graph.modules(),
            fipe::check::Options::default(),
            Some(file.stem()),
        )
        .unwrap();
        if let Err(at) = code.for_native(Host::data_members(), |_| ()) {
            refused.push((name, at));
        }
    }
    assert!(refused.is_empty(), "{refused:?}");
}

fn script_fuel(
    group: &str,
    name: &str,
    args: &[&str],
    file: Option<&str>,
    checked: bool,
    header: &fipe::decl::Declarations,
) -> u64 {
    use fipe::{
        admission::{CheckedMachine, Executable, InputDescriptor, RunLimits},
        check::Standalone,
        embed::Outcome,
        value::Value,
    };
    let dir = fresh(
        group,
        name,
        if checked {
            "checked-fuel"
        } else {
            "trusted-fuel"
        },
    );
    let script = dir.join(format!("{name}.fipe"));
    if (group, name) == ("examples", "01-files") {
        // Pin the listings used by this example to the same data on every host.
        let listing = dir.join("listing");
        fs::create_dir(&listing).unwrap();
        fs::File::create(listing.join("large.conf"))
            .unwrap()
            .set_len(1_000_001)
            .unwrap();
        fs::write(dir.join("notes.md"), "a note\n").unwrap();
        let source = fs::read_to_string(&script).unwrap();
        let source = source
            .replace("/var/log", "./listing")
            .replace("/tmp", "./listing")
            .replace("/etc", "./listing");
        fs::write(&script, source).unwrap();
    }
    let graph = fipe_host::Graph::read(&script).unwrap();
    let (entry, main) = graph.entry();
    let bytes = input(&dir, file);
    let mut host = host(&dir, args);
    if checked {
        let files = graph
            .files()
            .map(|(file, _)| (file.stem().to_owned(), file.text().to_owned()))
            .collect();
        let code = Executable::check_script(
            entry.text(),
            entry.stem(),
            files,
            header,
            fipe::check::Options::default(),
            fipe::admission::Limits::default(),
            RunLimits::default(),
        )
        .unwrap()
        .into_executable()
        .unwrap();
        let profile = Host::profile(fipe_host::interface()).unwrap();
        let mut machine = CheckedMachine::new(std::rc::Rc::new(profile), None);
        let limits = RunLimits::default();
        let mut outcome = machine
            .run_with_input_from(&code, limits, |spot| -> Result<Value, ()> {
                match spot {
                    InputDescriptor::Text => {
                        Ok(Value::text(std::str::from_utf8(&bytes).unwrap()))
                    }
                    InputDescriptor::Bytes => Ok(Value::bytes(&bytes)),
                    _ => Err(()),
                }
            })
            .unwrap();
        while let Outcome::Request(_) = outcome {
            let (call, reply) =
                machine.dispatch(&mut host, limits).unwrap().into_parts();
            outcome = machine.reply(&call, reply, limits).unwrap();
        }
        machine.charged()
    } else {
        let code = Standalone::check(
            main,
            header,
            graph.modules(),
            fipe::check::Options::default(),
            Some(entry.stem()),
        )
        .unwrap();
        code.with_data_machine(None, |program, machine| {
            let input =
                fipe_host::input(program, &mut bytes.as_slice()).unwrap();
            let mut outcome = machine.start(input).unwrap();
            while let Outcome::Request(request) = outcome {
                outcome = machine
                    .reply(host.answer(&request, &program.tables.borrow()));
            }
            machine.charged()
        })
    }
}

#[test]
#[ignore = "real checked and trusted Standard runs in fresh directories"]
fn standalone_scripts_keep_their_vm_fuel() {
    let expected = [
        32, 5420, 210, 2631, 8211, 361, 8185, 395, 116, 1015, 331, 83, 2181,
        19, 13, 0, 49,
    ];
    for ((group, name, args, file), expected) in SCRIPTS.iter().zip(expected) {
        for header in [plain_header(), fipe_host::declarations()] {
            for checked in [false, true] {
                let fuel =
                    script_fuel(group, name, args, *file, checked, &header);
                assert_eq!(fuel, expected, "{group}/{name} checked={checked}");
            }
        }
    }
}
