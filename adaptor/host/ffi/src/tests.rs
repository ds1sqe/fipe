use super::{abi, values, Error, Reply, Value};
use std::ptr;

fn check(error: &Error, id: &str, message: &str) {
    assert_eq!(error.entry().unwrap().id, id);
    assert_eq!(error.to_string(), message);
    assert_eq!(error.diagnostic().lines().count(), 1);
}

#[test]
fn nonempty_buffers_check_address_alignment_and_length_in_order() {
    let data = [0xff_u8];
    let values = [abi::Value::default(); 2];
    let offset = values.as_ptr().wrapping_byte_add(1);
    // Only the metadata is checked. Nothing reads from these addresses.
    for (result, id) in [
        (
            values::check_nonempty_buffer::<u8>(ptr::null(), 1),
            "NAT056",
        ),
        (
            values::check_nonempty_buffer::<abi::Value>(ptr::null(), 1),
            "NAT056",
        ),
        (values::check_nonempty_buffer(offset, 1), "NAT057"),
        (
            values::check_nonempty_buffer(data.as_ptr(), usize::MAX),
            "NAT058",
        ),
        (
            values::check_nonempty_buffer::<u8>(ptr::null(), usize::MAX),
            "NAT056",
        ),
        (values::check_nonempty_buffer(offset, usize::MAX), "NAT057"),
    ] {
        check(&result.unwrap_err(), id, "invalid native slice");
    }
    values::check_nonempty_buffer(data.as_ptr(), data.len()).unwrap();
    values::check_nonempty_buffer(values.as_ptr(), values.len()).unwrap();
    // A null pointer with length zero denotes empty text.
    assert_eq!(unsafe { values::text(abi::Bytes::default()) }.unwrap(), "");
}

#[test]
fn a_repeat_precedes_the_first_value_and_the_call_status() {
    let value = abi::Value::default();
    let other = abi::Value::integer(2);
    let tag = abi::Value { tag: 99, ..value };
    for status in [0, 1, 8] {
        check(
            &Reply::default().finish(status).unwrap_err(),
            "NAT050",
            "provider emitted no reply",
        );
        for (first, second, recorded) in
            [(&value, &value, 0), (&value, &other, 0), (&tag, &other, 1)]
        {
            let mut reply = Reply::default();
            // Check the adapter directly. A provider emits exactly once.
            assert_eq!(unsafe { reply.record(first) }, recorded);
            assert!(!reply.duplicate);
            assert_eq!(unsafe { reply.record(second) }, 1);
            assert!(reply.duplicate);
            if recorded == 0 {
                assert!(matches!(reply.value, Some(Ok(Value::Unit))));
            } else {
                assert!(matches!(reply.value, Some(Err(Error::ReplyTag(99)))));
            }
            check(
                &reply.finish(status).unwrap_err(),
                "NAT049",
                "provider emitted more than one reply",
            );
        }
    }
}

#[test]
fn a_single_reply_is_decoded_before_the_call_status() {
    for status in [0, 1, 8] {
        for (value, id) in [
            (abi::Value::float(f64::NEG_INFINITY), "NAT063"),
            (
                abi::Value {
                    tag: 99,
                    ..abi::Value::default()
                },
                "NAT064",
            ),
        ] {
            let mut reply = Reply::default();
            assert_eq!(unsafe { reply.record(&raw const value) }, 1);
            check(
                &reply.finish(status).unwrap_err(),
                id,
                "unknown native tag or nonfinite float",
            );
        }
        let mut reply = Reply::default();
        let value = abi::Value::integer(42);
        assert_eq!(unsafe { reply.record(&raw const value) }, 0);
        let result = reply.finish(status);
        match status {
            0 => assert_eq!(result.unwrap(), Value::Int(42)),
            1 => check(
                &result.unwrap_err(),
                "NAT052",
                "a host Fault must be UTF-8 text",
            ),
            _ => check(
                &result.unwrap_err(),
                "NAT053",
                "unknown provider call status",
            ),
        }
    }
}

#[test]
fn binding_requires_the_same_label_and_scalar_tags() {
    let tags = [abi::INTEGER, abi::TEXT];
    super::check_binding("show", &tags, Ok(("show", tags.to_vec()))).unwrap();
    for signature in [
        Ok(("another", tags.to_vec())),
        Ok(("show", vec![abi::INTEGER, abi::UNIT])),
        Err(Error::DeclarationType),
        Err(Error::ProviderModule {
            expected: "first".into(),
            actual: "second".into(),
        }),
    ] {
        let error = super::check_binding("show", &tags, signature).unwrap_err();
        assert!(
            matches!(&error, Error::Mismatch { member } if member == "show")
        );
        check(
            &error,
            "NAT012",
            "the call is not the member `show` this entry was bound for",
        );
        assert_eq!(error.diagnostic(),
            "error[NAT012] native.defect: the call does not match the bound member `show`");
    }
}
