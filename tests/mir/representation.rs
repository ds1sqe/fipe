//! Sizes of runtime values and MIR operands.

use super::*;

#[test]
fn a_value_is_sixteen_bytes() {
    assert_eq!(core::mem::size_of::<Value>(), 16);
}

#[test]
fn an_operand_is_sixteen_bytes() {
    assert_eq!(core::mem::size_of::<mir::Operand>(), 16);
}
