use super::*;

#[test]
fn every_type_form_round_trips_without_tables_or_evidence() {
    let source = hir::Type::Tuple(vec![
        hir::Type::Unit,
        hir::Type::Parameter(3),
        hir::Type::Session(4),
        hir::Type::Number(Magnitude::parse("19", 10).unwrap()),
        hir::Type::Meaning {
            index: 5,
            arguments: vec![hir::Type::Unit],
        },
        hir::Type::Array {
            element: Box::new(hir::Type::Parameter(2)),
            length: Box::new(hir::Type::Number(
                Magnitude::parse("0", 10).unwrap(),
            )),
        },
        hir::Type::Function {
            parameter: Box::new(hir::Type::Unit),
            result: Box::new(hir::Type::Session(1)),
        },
        hir::Type::Packed(vec![hir::Type::Unit]),
        hir::Type::All(vec![hir::Type::Unit]),
        hir::Type::Not(Box::new(hir::Type::Unit)),
        hir::Type::Sum(vec![hir::Type::Unit]),
    ]);
    let value = Value::Packed(Rc::new(
        Packed::from_data(source, hir::Type::Parameter(9), &Value::Int(7))
            .unwrap(),
    ));
    let mut encoded = Vec::new();
    value_into(&mut encoded, &value, false).unwrap();
    assert_eq!(&encoded[..8], &11_u64.to_le_bytes());
    let decoded = Reader(&encoded).value(false).unwrap();
    assert_eq!(decoded, value);
    let (Value::Packed(original), Value::Packed(decoded)) = (&value, &decoded)
    else {
        unreachable!()
    };
    assert_eq!(original.source_type(), decoded.source_type());
    assert_eq!(original.target_type(), decoded.target_type());
    assert_eq!(decoded.value(), &Value::Int(7));
}

#[test]
fn legacy_packed_tag_is_rejected_and_function_policy_is_unchanged() {
    assert_eq!(
        Reader(&9_u64.to_le_bytes()).value(false),
        Err(Error::Tag(9))
    );
    assert_eq!(
        Reader(&10_u64.to_le_bytes()).value(false),
        Err(Error::Tag(10))
    );
    assert_eq!(Reader(&10_u64.to_le_bytes()).value(true), Ok(function()));
}

#[test]
fn nested_wide_headers_cannot_reuse_their_siblings_byte_quota() {
    let mut malformed = Vec::new();
    for _ in 0..2 {
        number(&mut malformed, 5);
        number(&mut malformed, 64);
    }
    for _ in 0..64 {
        number(&mut malformed, 0);
    }
    let mut reader = Reader(&malformed);
    assert!(matches!(reader.type_root(), Err(Error::Short)));
    assert_eq!(
        reader.0.len(),
        64 * 8,
        "reject at the second header before allocating its children"
    );
    let mut valid = Vec::new();
    number(&mut valid, 5);
    number(&mut valid, 64);
    for _ in 0..64 {
        number(&mut valid, 0);
    }
    let root = fipe::value::Meaning::new(Reader(&valid).type_root().unwrap());
    assert!(
        matches!(root.as_type(),hir::Type::Tuple(parts) if parts.len()==64)
    );
}

#[test]
fn deep_complete_and_partial_type_roots_drop_iteratively() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut root = hir::Type::Unit;
            for _ in 0..4096 {
                root = hir::Type::Not(Box::new(root));
            }
            let root = fipe::value::Meaning::new(root);
            let mut encoded = Vec::new();
            type_into(&mut encoded, root.as_type());
            let decoded = fipe::value::Meaning::new(
                Reader(&encoded).type_root().unwrap(),
            );
            let mut work = vec![decoded.as_type()];
            let mut nodes = 0;
            while let Some(ty) = work.pop() {
                nodes += 1;
                if let hir::Type::Not(inner) = ty {
                    work.push(inner);
                }
            }
            assert_eq!(nodes, 4097);
            // A complete deep first child must be cleaned when its sibling is short.
            let mut partial = Vec::new();
            number(&mut partial, 5);
            number(&mut partial, 2);
            partial.extend(encoded);
            number(&mut partial, 4);
            assert!(matches!(Reader(&partial).type_root(), Err(Error::Short)));
        })
        .unwrap()
        .join()
        .unwrap();
}
