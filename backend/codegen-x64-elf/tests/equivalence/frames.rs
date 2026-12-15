//! Wire encoding of values in calls, completion frames and host replies.

use super::*;

#[test]
fn every_value_crosses_the_pipe_a_function_only_where_shown() {
    use fipe_base::token::Span;
    use fipe_value::value::{Packed, Record};
    use std::rc::Rc;
    let big = value::arith::mul(&Value::Int(i64::MAX), &Value::Int(-3));
    let record = Value::Record(Rc::new(Record {
        meaning: 4,
        constructor: 1,
        fields: vec![Value::text("é"), Value::F32(1.5), Value::F64(-0.25)],
    }));
    let parts = vec![
        Value::Unit,
        Value::Int(i64::MIN),
        big,
        record,
        Value::Tuple(Rc::new(vec![Value::bytes(b"ab"), Value::seq(vec![])])),
        Value::Packed(Rc::new(
            Packed::from_data(
                hir::Type::Meaning {
                    index: 9,
                    arguments: vec![hir::Type::Unit],
                },
                hir::Type::Meaning {
                    index: 10,
                    arguments: vec![],
                },
                &Value::Int(1),
            )
            .unwrap(),
        )),
    ];
    let frame = Frame::Call {
        request: Request::Call {
            declaration: 3,
            arguments: parts.clone(),
            environment: vec![(2, Value::text("cwd"))],
        },
        lines: vec![(7, Value::seq(parts))],
    };
    let bytes = frame.encode().unwrap();
    assert_eq!(Frame::decode(&bytes), Ok(frame));
    for reason in [
        Reason::Budget,
        Reason::NotExact {
            value: "1.5".into(),
            target: "Integer".into(),
        },
        Reason::Failed {
            entry: 2,
            value: "300".into(),
        },
        Reason::Host("no entry".into()),
    ] {
        let done = Frame::Done {
            result: Err(Fault {
                span: Span { start: 3, end: 9 },
                namespace: 1,
                reason,
            }),
            lines: Vec::new(),
            charged: 42,
        };
        assert_eq!(Frame::decode(&done.encode().unwrap()), Ok(done));
    }
    let reply = Err(String::from("no host"));
    let bytes = codec::encode_reply(&reply).unwrap();
    assert_eq!(codec::decode_reply(&bytes), Ok(reply));
    assert_eq!(Frame::decode(&bytes[..4]), Err(codec::Error::Short));
    // A function crosses only where the host shows it: in the lines,
    // not in a request's arguments or a reply.
    let function = Value::Tuple(Rc::new(vec![codec::function()]));
    let call = |arguments, lines| Frame::Call {
        request: Request::Call {
            declaration: 0,
            arguments,
            environment: Vec::new(),
        },
        lines,
    };
    let shown = call(Vec::new(), vec![(1, function.clone())]);
    assert_eq!(Frame::decode(&shown.encode().unwrap()), Ok(shown));
    let asked = call(vec![function.clone()], Vec::new()).encode();
    assert_eq!(asked, Err(codec::Error::Opaque));
    let replied = codec::encode_reply(&Ok(function));
    assert_eq!(replied, Err(codec::Error::Opaque));
    let mut forged = codec::encode_reply(&Ok(Value::Unit)).unwrap();
    forged[8] = 10;
    assert_eq!(codec::decode_reply(&forged), Err(codec::Error::Tag(10)));
    let witness = Value::Meaning(Rc::new(value::Meaning::new(hir::Type::Unit)));
    let opaque = codec::encode_reply(&Ok(witness));
    assert_eq!(opaque, Err(codec::Error::Opaque));
}
