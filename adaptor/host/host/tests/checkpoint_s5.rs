//! Scenario 5, memory route: one checked session prepares a table from
//! four shared records once, then revised suffixes run against the
//! retained preparation on the same machine. Each suffix is a session
//! line that runs and is then withdrawn, completed or Faulted, so the
//! next one starts from the preparation alone and nothing is read or
//! prepared again.
#![cfg(unix)]
use fipe_admit::admit::{
    CheckedAccepted, CheckedMachine, CheckedReport, CheckedSession, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    Transport,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host_contract::CheckedDeclarations;
use fipe_host_runtime::{
    data::{DataGrants, DataLimits, GrantControl, SharedRecord},
    work::{Context, Host, Limits as WorkLimits, Progress},
};
use fipe_semantic::decl::Declarations;
use fipe_value::value::{Reason, Value};
use std::rc::Rc;

const FUEL: u64 = 10_000_000;

/// The row names and the record each holds: its counter is the row's
/// `x`, its tag the row's position.
const ROWS: [(&str, [i64; 2]); 4] = [
    ("a", [10, 0]),
    ("b", [20, 1]),
    ("c", [30, 2]),
    ("d", [40, 3]),
];

const PREPARATION: &str = "\
use data
type Row { name: String, x: I64, sq: I64, tag: I64 }
table: Vec<Row> = data.rows () | map ((name, x, tag) => Row name x (x * x) tag)
alias = table
total = table | map (r => r.sq) | sum
one = 1
bytes: Vec<U8> = [1, 0, 0, 0]
score: I64 -> Natural -> I64 = k t => table | filter (r => r.x > t) | map (r => r.sq * k) | sum
doubled = score 2
over = t => alias | filter (r => r.x > t)";

// `doubled` is read after the line's `sum`.
const SUFFIX_A: &str =
    "(table | filter (r => r.x > 15) | map (r => r.sq) | sum, doubled 15)";
const SUFFIX_B: &str = "(over 25 | map (r => r.sq) | sum, doubled 25)";

/// A field is bound through the record's schema, then read.
const READ: DataGrants = DataGrants {
    schema: true,
    read: true,
    write: false,
    atomic: false,
};

const NONE: DataGrants = DataGrants {
    schema: false,
    read: false,
    write: false,
    atomic: false,
};

/// The four records, the application's grant controls over them, and
/// the host-runtime Host that reads them through its own `app.data`
/// members. `rows` counts the Fipe `data.rows` calls.
struct Provider {
    records: Vec<SharedRecord>,
    controls: Vec<GrantControl>,
    context: Context,
    host: Host,
    rows: usize,
}

impl Provider {
    fn new() -> Self {
        let mut host = Host::with_limits(WorkLimits::default()).unwrap();
        let mut records = Vec::new();
        let mut controls = Vec::new();
        for (name, values) in ROWS {
            let record =
                SharedRecord::new(values, DataLimits::default()).unwrap();
            let (attachment, control) = record.attach(READ).unwrap();
            host.register_data(name, attachment).unwrap();
            records.push(record);
            controls.push(control);
        }
        Self {
            records,
            controls,
            context: Context::default(),
            host,
            rows: 0,
        }
    }

    /// Successful reads summed over the four records.
    fn reads(&self) -> u64 {
        self.records
            .iter()
            .map(|record| record.status().unwrap().successful_reads())
            .sum()
    }

    /// Withdraw every grant: any later read is Denied.
    fn revoke(&self) {
        for control in &self.controls {
            control.set(NONE).unwrap();
        }
    }

    /// Read every row's counter and tag in one host-runtime execution:
    /// the counter as the record's row value, the tag through a field
    /// (the Host holds at most four fields at once).
    fn table(&mut self) -> Result<Value, String> {
        let reads: Vec<String> = ROWS
            .iter()
            .flat_map(|(name, _)| {
                let record = format!("data.record \"{name}\"");
                [
                    format!("data.get ({record})"),
                    format!("data.read (data.field ({record}) \"tag\")"),
                ]
            })
            .collect();
        let checked = self
            .context
            .prepare(&format!("({})", reads.join(", ")))
            .map_err(|refusal| format!("{refusal:?}"))?;
        let (_, progress) = self
            .context
            .execute(&mut self.host, &checked, None)
            .map_err(|refusal| format!("{refusal:?}"))?;
        let Progress::Done(result) = progress else {
            return Err(String::from("the reads did not complete"));
        };
        let Value::Tuple(fields) =
            result.map_err(|fault| format!("{:?}", fault.reason))?
        else {
            panic!("the reads give a tuple")
        };
        Ok(Value::seq(
            ROWS.iter()
                .zip(fields.chunks(2))
                .map(|((name, _), pair)| {
                    tuple(vec![
                        Value::text(name),
                        pair[0].clone(),
                        pair[1].clone(),
                    ])
                })
                .collect(),
        ))
    }
}

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module("data", "pub rows: () -> Vec<String * I64 * I64>")
        .unwrap();
    declarations
}

fn offers() -> Rc<Offers<'static, Provider, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&declarations(), &[], Limits::default())
            .unwrap();
    let offer_rows = (0..checked_declarations.members().len())
        .filter_map(|selector| checked_declarations.declaration(selector))
        .map(|declaration| {
            Offer::new(
                declaration,
                Transport::Value,
                |provider: &mut Provider, _: HostCall<'_>| {
                    provider.rows += 1;
                    Reply::Value(provider.table())
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

#[derive(Debug, PartialEq)]
enum End {
    Value(Value),
    Fault(Reason),
    /// The checked machine did not run the line.
    Refused(RunError),
}

/// The checked session, its machine and the shared records they read.
struct Scenario {
    session: CheckedSession,
    machine: CheckedMachine<'static, Provider, Reply>,
    provider: Provider,
}

impl Scenario {
    /// Check and run the preparation once.
    fn prepared() -> Self {
        let session = CheckedSession::new(
            declarations(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut scenario = Self {
            session,
            machine: CheckedMachine::new(offers(), Some(FUEL)),
            provider: Provider::new(),
        };
        let (end, _) = scenario.line(PREPARATION);
        assert_eq!(end, End::Value(Value::Unit), "the preparation runs");
        scenario
    }

    fn check(&mut self, text: &str) -> CheckedReport {
        let Outcome::Done(report) = self.session.line(text) else {
            panic!("no file modules are used")
        };
        report.unwrap()
    }

    /// Check, accept and run one line; the ticket withdraws it.
    fn line(&mut self, text: &str) -> (End, CheckedAccepted) {
        let report = self.check(text);
        assert_eq!(report.diagnostics(), [], "{text}");
        let accepted = report.accepted().unwrap().clone();
        let code = report.into_executable().unwrap();
        let limits = RunLimits::default();
        let mut outcome = match self.machine.run(&code, limits) {
            Ok(outcome) => outcome,
            Err(refusal) => return (End::Refused(refusal), accepted),
        };
        while let Outcome::Request(_) = outcome {
            let (call, reply) = self
                .machine
                .dispatch(&mut self.provider, limits)
                .unwrap()
                .into_parts();
            outcome = self.machine.reply(&call, reply, limits).unwrap();
        }
        let end = match outcome {
            Outcome::Done(Ok(value)) => End::Value(value),
            Outcome::Done(Err(fault)) => End::Fault(fault.reason),
            Outcome::Request(_) => unreachable!(),
        };
        (end, accepted)
    }

    /// Take a line back from the session and then from the machine.
    fn withdraw(&mut self, accepted: &CheckedAccepted) {
        let withdrawal = self.session.withdraw(accepted).unwrap().unwrap();
        self.machine.withdraw(&withdrawal).unwrap();
    }

    /// Run a suffix against the preparation and take it back.
    fn suffix(&mut self, text: &str) -> End {
        let (end, accepted) = self.line(text);
        self.withdraw(&accepted);
        end
    }

    /// Every stored global, by label, in definition order.
    fn globals(&self) -> Vec<(String, Value)> {
        let view = self.machine.view().unwrap();
        let tables = view.tables();
        self.machine
            .globals()
            .map(|(at, value)| {
                (tables.definitions[at].label.clone(), value.clone())
            })
            .collect()
    }

    fn global(&self, label: &str) -> Value {
        self.globals()
            .into_iter()
            .find(|(name, _)| name == label)
            .unwrap_or_else(|| panic!("no global {label}"))
            .1
    }

    /// Calls and reads so far: the preparation's alone are (1, 8).
    fn effects(&self) -> (usize, u64) {
        (self.provider.rows, self.provider.reads())
    }
}

const fn int(n: i64) -> Value {
    Value::Int(n)
}

fn tuple(parts: Vec<Value>) -> Value {
    Value::Tuple(Rc::new(parts))
}

fn pair(a: i64, b: i64) -> End {
    End::Value(tuple(vec![int(a), int(b)]))
}

fn bytes() -> Value {
    Value::seq(vec![int(1), int(0), int(0), int(0)])
}

/// The same allocation, not only equal contents.
fn same_seq(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Seq(a), Value::Seq(b)) if Rc::ptr_eq(a, b))
}

/// The globals are unchanged and `table` and `alias` are the very
/// allocation the preparation stored.
#[track_caller]
fn assert_intact(scenario: &Scenario, prepared: &[(String, Value)]) {
    assert_eq!(scenario.globals(), prepared);
    let table = &prepared.iter().find(|(name, _)| name == "table").unwrap().1;
    assert!(same_seq(&scenario.global("table"), table));
    assert!(same_seq(&scenario.global("alias"), table));
}

#[test]
fn preparation_reads_each_record_field_once() {
    let scenario = Scenario::prepared();
    assert_eq!(scenario.effects(), (1, 8));
    assert_eq!(scenario.global("total"), int(3000));
    assert_eq!(scenario.global("one"), int(1));
    assert_eq!(scenario.global("bytes"), bytes());
    let table = scenario.global("table");
    assert!(same_seq(&table, &scenario.global("alias")));
    let Value::Seq(rows) = &table else {
        panic!("the table is a Vec")
    };
    assert_eq!(rows.len(), 4);
    // Each row carries its name, x, x squared and tag, in record order.
    for (row, (name, [x, tag])) in rows.iter().zip(ROWS) {
        let Value::Record(record) = row else {
            panic!("a row is a Row")
        };
        assert_eq!(
            record.fields,
            [Value::text(name), int(x), int(x * x), int(tag)]
        );
    }
    assert!(matches!(scenario.global("doubled"), Value::Function(_)));
}

#[test]
fn two_revised_suffixes_reuse_the_preparation() {
    let mut scenario = Scenario::prepared();
    let prepared = scenario.globals();
    assert_eq!(scenario.suffix(SUFFIX_A), pair(2900, 5800));
    assert_intact(&scenario, &prepared);
    assert_eq!(scenario.suffix(SUFFIX_B), pair(2500, 5000));
    assert_intact(&scenario, &prepared);
    // A suffix given again after another one answers the same.
    assert_eq!(scenario.suffix(SUFFIX_A), pair(2900, 5800));
    assert_intact(&scenario, &prepared);
    assert_eq!(scenario.effects(), (1, 8));
}

#[test]
fn suffixes_make_no_host_call() {
    let mut scenario = Scenario::prepared();
    // A suffix that read the records again would now be Denied.
    scenario.provider.revoke();
    assert_eq!(scenario.suffix(SUFFIX_A), pair(2900, 5800));
    assert_eq!(scenario.suffix(SUFFIX_B), pair(2500, 5000));
    assert_eq!(scenario.effects(), (1, 8));
    // The revocation itself is live: a fresh read is Denied.
    assert_eq!(
        scenario.provider.table(),
        Err(String::from("Host(\"Denied\")"))
    );
}

#[test]
fn guard_fault_is_withdrawn_and_a_healthy_suffix_runs() {
    let mut scenario = Scenario::prepared();
    let prepared = scenario.globals();
    // Row a's tag is 0, so the filled `doubled` meets -1 at run time
    // and the original Natural guard on `score`'s threshold refutes it.
    let End::Fault(Reason::Failed { value, .. }) =
        scenario.suffix("table | map (r => doubled (r.tag - 1))")
    else {
        panic!("the guard Faults")
    };
    assert_eq!(value, "-1");
    assert_intact(&scenario, &prepared);
    assert_eq!(scenario.suffix(SUFFIX_A), pair(2900, 5800));
    assert_eq!(scenario.suffix(SUFFIX_B), pair(2500, 5000));
    assert_intact(&scenario, &prepared);
    assert_eq!(scenario.effects(), (1, 8));
}

#[test]
fn a_constant_negative_threshold_is_refuted_at_check() {
    let mut scenario = Scenario::prepared();
    let report = scenario.check("doubled (0 - 1)");
    assert_ne!(report.diagnostics(), []);
    assert!(report.accepted().is_none());
    assert_eq!(scenario.suffix(SUFFIX_A), pair(2900, 5800));
}

#[test]
fn scalar_and_byte_controls() {
    let mut scenario = Scenario::prepared();
    assert_eq!(
        scenario.suffix("(one, bytes, total)"),
        End::Value(tuple(vec![int(1), bytes(), int(3000)]))
    );
    assert_ne!(scenario.global("one"), scenario.global("bytes"));
    assert_eq!(scenario.effects(), (1, 8));
}

#[test]
fn a_suffix_binding_does_not_reach_the_next_suffix() {
    let mut scenario = Scenario::prepared();
    let prepared = scenario.globals();
    assert_eq!(
        scenario.suffix("bonus = 7\nbonus + one"),
        End::Value(int(8))
    );
    assert_intact(&scenario, &prepared);
    assert!(scenario.session.withdrawn("bonus"));
    let report = scenario.check("bonus");
    assert_ne!(report.diagnostics(), []);
    assert!(report.accepted().is_none());
    assert_eq!(scenario.suffix(SUFFIX_B), pair(2500, 5000));
    assert_intact(&scenario, &prepared);
}

#[test]
fn a_global_callable_read_after_another_call_is_admitted() {
    let mut scenario = Scenario::prepared();
    let prepared = scenario.globals();
    // `doubled` read after a call of itself, and called before the
    // line's `sum`.
    assert_eq!(
        scenario.suffix("(doubled 15, doubled 25)"),
        pair(5800, 5000)
    );
    assert_intact(&scenario, &prepared);
    assert_eq!(
        scenario.suffix(
            "{ d = doubled 15
  (table | filter (r => r.x > 15) | map (r => r.sq) | sum, d) }"
        ),
        pair(2900, 5800)
    );
    assert_intact(&scenario, &prepared);
    assert_eq!(scenario.effects(), (1, 8));
}
