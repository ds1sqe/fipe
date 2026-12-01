use super::*;

#[test]
fn encoded_reply_limit_accepts_true_boundary_and_refuses_larger_payloads() {
    let maximum = usize::try_from(MAX_REPLY_BYTES).unwrap();
    for size in [maximum - 25, maximum - 24, maximum - 23] {
        let reply = Ok(Value::Text(Rc::new("x".repeat(size))));
        let encoded = encode_reply(&reply);
        if size + 24 > maximum {
            assert_eq!(encoded, Err(Error::TooLong(MAX_REPLY_BYTES + 1)));
        } else {
            let encoded = encoded.unwrap();
            assert_eq!(encoded.len(), size + 24);
            assert_eq!(decode_reply(&encoded).unwrap(), reply);
        }
    }
}

#[test]
fn resource_value_boundary_memo_counts_stored_edges_without_owned_copies() {
    let mut shared = Value::Tuple(Rc::new(vec![Value::Int(7)]));
    for _ in 0..12 {
        shared = Value::Tuple(Rc::new(vec![shared.clone(), shared]));
    }
    let (found, visits) = carrier_scan([&shared]);
    assert!(!found);
    assert!(visits <= 32, "shared graph revisited {visits} nodes");
    let Value::Tuple(parts) = &shared else {
        unreachable!()
    };
    let owners = Rc::strong_count(parts);
    assert!(!carrier_scan([&shared, &shared]).0);
    assert_eq!(Rc::strong_count(parts), owners);
    let mut declarations = Declarations::new();
    declarations
        .module("csv", "pub type resource Table\npub get: Table")
        .unwrap();
    let module = parse(lex("use csv\nf = _ => csv.get")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let ty = fipe::value::resource::ResourceType::registered(
        &unit.tables(),
        "csv",
        "Table",
    )
    .unwrap();
    let resource = fipe::value::resource::ResourceDomain::new()
        .issue(&ty, Rc::from(&b"memo-private-entry"[..]));
    let hidden = Value::Function(Rc::new(Closure {
        body: usize::MAX,
        captures: vec![resource],
        meanings: vec![],
        filled: vec![shared],
        guards: vec![],
    }));
    let aliases = Value::Tuple(Rc::new(vec![hidden.clone(), hidden.clone()]));
    assert_eq!(encode_reply(&Ok(aliases.clone())), Err(Error::Opaque));
    assert_eq!(
        Frame::Done {
            result: Ok(aliases.clone()),
            lines: vec![(0, aliases)],
            charged: 0
        }
        .encode(),
        Err(Error::Opaque)
    );
    let (found, visits) = carrier_scan([&hidden]);
    assert!(found);
    assert!(visits <= 36);
    assert_eq!(
        Frame::Done {
            result: Ok(Value::Unit),
            lines: vec![(0, hidden)],
            charged: 0
        }
        .encode(),
        Err(Error::Opaque)
    );
}
