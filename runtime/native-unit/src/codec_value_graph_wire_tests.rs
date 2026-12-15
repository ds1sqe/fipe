use super::*;

fn nested(mut value: Value, depth: usize) -> Value {
    for _ in 0..depth {
        value = Value::Tuple(Rc::new(vec![value]));
    }
    value
}
fn pair(value: Value) -> Value {
    Value::Tuple(Rc::new(vec![value.clone(), value]))
}
fn children(value: &Value) -> &[Value] {
    let Value::Tuple(parts) = value else {
        panic!("tuple")
    };
    parts
}
fn same_allocation(a: &Value, b: &Value) -> bool {
    value_allocation(a).is_some() && value_allocation(a) == value_allocation(b)
}

#[test]
fn every_data_container_preserves_its_shared_identity() {
    for child in [
        Value::seq(vec![Value::Int(7)]),
        Value::Tuple(Rc::new(vec![Value::Int(7)])),
        Value::Record(Rc::new(Record {
            meaning: 4,
            constructor: 2,
            fields: vec![Value::Int(7)],
        })),
        Value::Packed(Rc::new(
            Packed::from_data(
                hir::Type::Unit,
                hir::Type::Parameter(3),
                &Value::Int(7),
            )
            .unwrap(),
        )),
    ] {
        let original = pair(child);
        let bytes = encode_reply(&Ok(original.clone())).unwrap();
        let decoded = decode_reply(&bytes).unwrap().unwrap();
        assert_eq!(decoded, original);
        let parts = children(&decoded);
        assert!(same_allocation(&parts[0], &parts[1]));
    }
}

#[test]
fn shared_vector_identity_keeps_sequence_and_tuple_kinds_distinct() {
    let parts = Rc::new(vec![Value::Int(7)]);
    let sequence = Value::Seq(parts.clone());
    let tuple = Value::Tuple(parts);
    let original = Value::Tuple(Rc::new(vec![
        sequence.clone(),
        tuple.clone(),
        sequence,
        tuple,
    ]));
    let decoded = decode_reply(&encode_reply(&Ok(original)).unwrap())
        .unwrap()
        .unwrap();
    let parts = children(&decoded);
    let (
        Value::Seq(first_sequence),
        Value::Tuple(first_tuple),
        Value::Seq(second_sequence),
        Value::Tuple(second_tuple),
    ) = (&parts[0], &parts[1], &parts[2], &parts[3])
    else {
        panic!("distinct kinds")
    };
    assert!(Rc::ptr_eq(first_sequence, second_sequence));
    assert!(Rc::ptr_eq(first_tuple, second_tuple));
    assert!(!Rc::ptr_eq(first_sequence, first_tuple));
}

#[test]
fn message_memo_spans_arguments_environment_lines_and_result() {
    let child = Value::Tuple(Rc::new(vec![Value::Int(7)]));
    let call = Frame::Call {
        request: Request::Call {
            declaration: 2,
            arguments: vec![child.clone()],
            environment: vec![(3, child.clone())],
        },
        lines: vec![(5, child.clone())],
    };
    let Frame::Call {
        request:
            Request::Call {
                arguments,
                environment,
                ..
            },
        lines,
    } = Frame::decode(&call.encode().unwrap()).unwrap()
    else {
        panic!("call")
    };
    assert!(same_allocation(&arguments[0], &environment[0].1));
    assert!(same_allocation(&arguments[0], &lines[0].1));
    let done = Frame::Done {
        result: Ok(child.clone()),
        lines: vec![(5, child)],
        charged: 9,
    };
    let Frame::Done {
        result: Ok(value),
        lines,
        ..
    } = Frame::decode(&done.encode().unwrap()).unwrap()
    else {
        panic!("done")
    };
    assert!(same_allocation(&value, &lines[0].1));
}

#[test]
fn unshared_bytes_are_unchanged_and_old_tree_reader_rejects_references() {
    // Frozen old tag-dispatch behavior, for the fixture's Unit/Int/Tuple subset.
    fn legacy(input: &mut Reader<'_>) -> Result<(), Error> {
        match input.number()? {
            0 => Ok(()),
            1 => {
                input.number()?;
                Ok(())
            }
            7 => {
                for _ in 0..input.number()? {
                    legacy(input)?;
                }
                Ok(())
            }
            tag => Err(Error::Tag(tag)),
        }
    }

    let plain = Value::Tuple(Rc::new(vec![Value::Int(7)]));
    let expected: Vec<_> = [0_u64, 7, 1, 1, 7]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    assert_eq!(encode_reply(&Ok(plain.clone())).unwrap(), expected);
    let bytes = encode_reply(&Ok(pair(plain))).unwrap();
    let mut old = Reader(&bytes);
    assert_eq!(old.number().unwrap(), 0);
    assert_eq!(legacy(&mut old), Err(Error::Tag(VALUE_REFERENCE)));
}

#[test]
fn forward_cyclic_unknown_and_cross_message_references_refuse() {
    for values in [
        vec![0_u64, VALUE_REFERENCE, 0],
        vec![0, VALUE_REFERENCE, u64::MAX],
        vec![0, 7, 1, VALUE_REFERENCE, 0],
    ] {
        let bytes: Vec<_> =
            values.into_iter().flat_map(u64::to_le_bytes).collect();
        assert_eq!(decode_reply(&bytes), Err(Error::Malformed));
    }
    let complete = encode_reply(&Ok(Value::Tuple(Rc::new(vec![])))).unwrap();
    assert!(decode_reply(&complete).is_ok());
    let fresh_ref: Vec<_> = [0_u64, VALUE_REFERENCE, 0]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    assert_eq!(decode_reply(&fresh_ref), Err(Error::Malformed));
}

#[test]
fn shown_function_containers_cannot_be_referenced_in_opaque_mode() {
    let value = Value::Tuple(Rc::new(vec![function()]));
    let mut bytes = Vec::new();
    let mut writer = ValueWriter::new(&mut bytes);
    writer.value(&value, true).unwrap();
    assert_eq!(writer.value(&value, false), Err(Error::Opaque));
    // A hostile stream can still spell the forbidden reference itself.
    number(&mut bytes, VALUE_REFERENCE);
    number(&mut bytes, 0);
    let mut raw = Reader(&bytes);
    let mut reader = ValueReader::new(&mut raw);
    assert!(reader.value(true).is_ok());
    assert_eq!(reader.value(false), Err(Error::Opaque));
    let mut bytes = Vec::new();
    let mut writer = ValueWriter::new(&mut bytes);
    writer.value(&value, true).unwrap();
    writer.value(&value, true).unwrap();
    let mut raw = Reader(&bytes);
    let mut reader = ValueReader::new(&mut raw);
    let first = reader.value(true).unwrap();
    let second = reader.value(true).unwrap();
    assert!(same_allocation(&first, &second));
}

#[test]
fn depth_limit_refuses_before_writing_the_next_header() {
    let over = nested(Value::Unit, MAX_VALUE_DEPTH + 1);
    let mut bytes = Vec::new();
    assert_eq!(value_into(&mut bytes, &over, false), Err(Error::Malformed));
    // Each admitted tuple contributes only its tag and child count.
    assert_eq!(bytes.len(), MAX_VALUE_DEPTH * 2 * size_of::<u64>());
}

#[test]
fn depth_bound_and_partial_value_type_cleanup_are_stack_bounded() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let value = nested(Value::Unit, MAX_VALUE_DEPTH);
            let bytes = encode_reply(&Ok(value.clone())).unwrap();
            assert_eq!(decode_reply(&bytes).unwrap(), Ok(value));
            let over = nested(Value::Unit, MAX_VALUE_DEPTH + 1);
            assert_eq!(encode_reply(&Ok(over)), Err(Error::Malformed));
            let mut over_bytes = Vec::new();
            number(&mut over_bytes, 0);
            for _ in 0..=MAX_VALUE_DEPTH {
                number(&mut over_bytes, 7);
                number(&mut over_bytes, 1);
            }
            number(&mut over_bytes, 0);
            assert_eq!(decode_reply(&over_bytes), Err(Error::Malformed));
            let mut partial = Vec::new();
            number(&mut partial, 0);
            number(&mut partial, 7);
            number(&mut partial, 2);
            value_into(
                &mut partial,
                &nested(Value::Unit, MAX_VALUE_DEPTH - 1),
                false,
            )
            .unwrap();
            number(&mut partial, 11);
            let mut ty = hir::Type::Unit;
            for _ in 0..4096 {
                ty = hir::Type::Not(Box::new(ty));
            }
            let ty = value::Meaning::new(ty);
            type_into(&mut partial, ty.as_type());
            assert!(matches!(decode_reply(&partial), Err(Error::Short)));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn references_cannot_insert_a_completed_subtree_beyond_the_depth_bound() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let target = nested(Value::Unit, 128);
            let mut allowed = Vec::new();
            let mut writer = ValueWriter::new(&mut allowed);
            writer.value(&target, false).unwrap();
            writer.value(&nested(target.clone(), 128), false).unwrap();
            let mut raw = Reader(&allowed);
            let mut reader = ValueReader::new(&mut raw);
            assert!(reader.value(false).is_ok());
            assert!(reader.value(false).is_ok());
            let mut denied = Vec::new();
            let mut writer = ValueWriter::new(&mut denied);
            writer.value(&target, false).unwrap();
            assert_eq!(
                writer.value(&nested(target.clone(), 129), false),
                Err(Error::Malformed)
            );
            let mut hostile = Vec::new();
            value_into(&mut hostile, &target, false).unwrap();
            for _ in 0..129 {
                number(&mut hostile, 7);
                number(&mut hostile, 1);
            }
            number(&mut hostile, VALUE_REFERENCE);
            number(&mut hostile, 127);
            let mut raw = Reader(&hostile);
            let mut reader = ValueReader::new(&mut raw);
            assert!(reader.value(false).is_ok());
            assert_eq!(reader.value(false), Err(Error::Malformed));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn shared_dags_encode_compactly_and_malformed_widths_do_not_reserve() {
    let mut value = Value::Int(7);
    for _ in 0..48 {
        value = pair(value);
    }
    let encoded = encode_reply(&Ok(value)).unwrap();
    assert!(
        encoded.len() < 2048,
        "one definition and one ref per shared level"
    );
    let decoded = decode_reply(&encoded).unwrap().unwrap();
    let mut next = &decoded;
    for _ in 0..48 {
        let parts = children(next);
        assert!(
            same_allocation(&parts[0], &parts[1])
                || matches!(
                    (&parts[0], &parts[1]),
                    (Value::Int(7), Value::Int(7))
                )
        );
        next = &parts[0];
    }
    assert_eq!(next, &Value::Int(7));
    let mut malformed = Vec::new();
    number(&mut malformed, 0);
    for _ in 0..2 {
        number(&mut malformed, 7);
        number(&mut malformed, 64);
    }
    for _ in 0..64 {
        number(&mut malformed, 0);
    }
    let mut raw = Reader(&malformed);
    assert_eq!(raw.number().unwrap(), 0);
    let mut reader = ValueReader::new(&mut raw);
    assert_eq!(reader.value(false), Err(Error::Short));
    assert_eq!(reader.input.0.len(), 64 * 8);
    let huge: Vec<_> = [0_u64, 7, u64::MAX]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    assert_eq!(decode_reply(&huge), Err(Error::Short));
    for end in 0..encoded.len() {
        assert!(decode_reply(&encoded[..end]).is_err());
    }
}
