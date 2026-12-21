// Short names track Context, checked code, execution and metadata ticket.
// Each test keeps the complete source-association scenario together.
#![allow(clippy::many_single_char_names)]
#![expect(
    clippy::too_many_lines,
    reason = "each test keeps the complete source-association scenario together"
)]

use super::metadata::{declared_length, MetadataError, SchemaPayload};
use super::*;
use crate::work::{Context, Host, Progress};
use fipe_admit::admit::{CheckedMachine, CheckedSession};
use fipe_analysis::analysis;
use fipe_base::meter::{
    declarations::Limits, OfferLimits, ProducerLimits, RunLimits,
};
use fipe_check::check;
use fipe_embed::embed::{Outcome, Reply};
use fipe_host_contract::{
    offers::{Offer, Offers, Transport},
    CheckedDeclarations,
};
use fipe_lex::lex::lex;
use fipe_parse::parse::parse_partial;
use fipe_semantic::{
    decl::{Declarations, Kind},
    resolve::Origin,
};
use fipe_value::value::{self, Value};
use std::{mem::size_of, rc::Rc};

#[test]
fn delayed_reorder_bytes_and_matching_poison_leave_no_result_entry() {
    for poison in [false, true] {
        let record = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
        let mut host = Host::default();
        host.register_data(
            "r",
            record
                .attach(DataGrants {
                    schema: true,
                    read: true,
                    write: true,
                    atomic: true,
                })
                .unwrap()
                .0,
        )
        .unwrap();
        let mut c = Context::default();
        let p = c
            .prepare("data.request_schema (data.record \"r\")")
            .unwrap();
        let (mut e, p) = c.execute(&mut host, &p, None).unwrap();
        let Progress::Metadata(t) = p else {
            panic!("pending")
        };
        let reply = e.take_metadata_reply(&host, &t).unwrap();
        let history = reply.snapshot().clone();
        if poison {
            let r = record.clone();
            assert!(std::thread::spawn(move || {
                let _guard = r.0.state.lock().unwrap();
                panic!("metadata poison");
            })
            .join()
            .is_err());
        } else {
            record.reorder(FieldOrder::TagCounter).unwrap();
            let state = record.lock().unwrap();
            assert_eq!(state.read(0), 7);
            assert_eq!(state.read(8), 2);
            println!("metadata reorder physical bytes {:?}, original offset0 is tag7, counter offset8",state.bytes);
        }
        let Progress::Done(Err(f)) =
            e.publish_metadata(&mut host, reply).ok().unwrap()
        else {
            panic!("fault")
        };
        assert_eq!(
            f.reason,
            value::Reason::Host(if poison { "Failed" } else { "Stale" }.into())
        );
        assert_eq!(f.span, history.site().span);
        let p = c.prepare("data.schema (data.record \"r\")").unwrap();
        if !poison {
            for _ in 0..3 {
                assert!(matches!(
                    c.execute(&mut host, &p, None).unwrap().1,
                    Progress::Done(Ok(_))
                ));
            }
        }
    }
}
#[test]
fn source_queries_use_actual_syntax_and_never_dispatch_external_effects() {
    let record = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let mut host = Host::default();
    host.register_data(
        "r",
        record
            .attach(DataGrants {
                schema: true,
                read: true,
                write: true,
                atomic: true,
            })
            .unwrap()
            .0,
    )
    .unwrap();
    let sentinel = "pub getter: () -> Integer\npub default_value: () -> Integer\npub predicate: () -> Integer\npub formatter: () -> Integer\npub defaulted: (value: Integer = 2) -> Integer";
    let mut declarations = Declarations::new();
    declarations.module("app.data", API).unwrap();
    declarations.module("sentinel", sentinel).unwrap();
    let labels = ["getter", "default_value", "predicate", "formatter"];
    // Offer each sentinel with a handler that counts calls, using
    // the declarations checked for this session.
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let offer_rows = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == *label)
                .unwrap();
            Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Scalar,
                move |counters: &mut [usize; 4], call| {
                    assert_eq!(call.arguments(), [Value::Unit]);
                    counters[index] += 1;
                    Value::Int(2)
                },
            )
        })
        .collect();
    let offers = Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    );
    let mut counters = [0usize; 4];
    let mut session = CheckedSession::new(
        declarations.clone(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(matches!(session.line("use sentinel"), Outcome::Done(Ok(_))));
    let limits = RunLimits::default();
    for label in labels {
        let Outcome::Done(report) =
            session.line(&format!("sentinel.{label} ()"))
        else {
            panic!("checked source")
        };
        let code = report.unwrap().into_executable().unwrap();
        let mut machine = CheckedMachine::new(offers.clone(), Some(1000));
        assert!(matches!(
            machine.run(&code, limits).unwrap(),
            Outcome::Request(_)
        ));
        let (call, value) = machine
            .dispatch(&mut counters, limits)
            .unwrap()
            .into_parts();
        assert!(matches!(
            machine
                .reply(&call, Reply::Value(Ok(value)), limits)
                .unwrap(),
            Outcome::Done(Ok(Value::Int(2)))
        ));
    }
    assert_eq!(counters, [1; 4]);
    let old = counters;
    let before = record.status().unwrap();
    let text="use app.data\nuse sentinel\ntype Point { pub counter: Integer, pub tag: Integer = 7 }\np = Point 2\np.counter";
    let snapshot = analysis::analyze(
        &parse_partial(lex(text)),
        &declarations,
        &[],
        analysis::Sources {
            texts: &[text, API, sentinel],
            current: 0,
            origins: &[
                (Origin::Host("app.data".into()), 1),
                (Origin::Host("sentinel".into()), 2),
            ],
            current_file: None,
        },
        analysis::Options::default(),
    )
    .unwrap();
    assert!(
        snapshot.diagnostics.is_empty(),
        "{:?}",
        snapshot.diagnostics
    );
    let namespace = declarations
        .modules
        .iter()
        .find(|ns| ns.name == "app.data")
        .unwrap();
    let sentinel_namespace = declarations
        .modules
        .iter()
        .find(|ns| ns.name == "sentinel")
        .unwrap();
    assert!(matches!(
        namespace.ty("Record").unwrap().kind,
        Kind::Type {
            resource: true,
            opaque: true,
            ..
        }
    ));
    assert!(namespace.value("request_schema").is_some());
    assert!(namespace.signature("request_schema").is_some());
    assert_eq!(
        declared_length(namespace, "Record"),
        Err(MetadataError::Unknown)
    );
    assert_eq!(
        declared_length(namespace, "absent"),
        Err(DataError::Name.into())
    );
    assert_eq!(
        declared_length(namespace, "record"),
        Err(DataError::Unsupported.into())
    );
    let Kind::Function { spots, .. } =
        sentinel_namespace.signature("defaulted").unwrap()
    else {
        panic!("signature")
    };
    let default = spots[0].default.unwrap();
    assert_eq!(
        sentinel[sentinel_namespace.module.expr(default).unwrap().span.start
            ..sentinel_namespace.module.expr(default).unwrap().span.end],
        *"2"
    );
    assert!(snapshot.typed.bindings().next().is_some());
    let shape = snapshot
        .typed
        .shapes
        .iter()
        .find(|s| s.constructors.iter().any(|c| c.name == "Point"))
        .unwrap();
    assert_eq!(shape.constructors[0].fields[0].name, "counter");
    assert!(shape.constructors[0].fields[1].default.is_some());
    assert_eq!(counters, old);
    assert_eq!(record.status().unwrap(), before);
    let mut context = Context::default();
    let checked = context
        .prepare("data.request_schema (data.record \"r\")")
        .unwrap();
    let (mut e, p) = context.execute(&mut host, &checked, None).unwrap();
    let Progress::Metadata(ticket) = p else {
        panic!("metadata")
    };
    let reply = e.take_metadata_reply(&host, &ticket).unwrap();
    let copied = record.status().unwrap();
    assert_eq!(copied.successful_reads(), 0);
    assert_eq!(
        copied.accounting().committed(Dimension::CopiedBytes),
        size_of::<SchemaPayload>() as u64
    );
    assert_eq!(reply.universal_positive(), Err(MetadataError::Unknown));
    assert_eq!(record.status().unwrap(), copied);
    let Progress::Done(Ok(schema)) =
        e.publish_metadata(&mut host, reply).ok().unwrap()
    else {
        panic!("schema")
    };
    let checked = context
        .prepare("s => data.read_schema s \"counter\"")
        .unwrap();
    let (_, p) = context.execute(&mut host, &checked, Some(schema)).unwrap();
    assert!(matches!(p, Progress::Done(Ok(Value::Int(2)))));
    assert_eq!(record.status().unwrap().successful_reads(), 1);
}
