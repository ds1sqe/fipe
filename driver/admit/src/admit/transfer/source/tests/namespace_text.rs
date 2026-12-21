extern crate std;
use super::super::*;
use crate::admit::transfer;
use crate::admit::TransferLimits;
use crate::codec::{Codec, Writer};
use crate::decl::Declarations;

/// Declarations whose texts carry CRLF line ends, a comment with a
/// non-ASCII letter and a last line without a newline.
fn declared() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .commands("# caf\u{e9}\r\npub run: Integer -> Integer")
        .unwrap();
    declarations
        .module("geo.shape", "pub area: Integer -> Integer\r\n")
        .unwrap();
    declarations
}

/// The bytes the declarations are sent as, and the declarations rebuilt
/// from them.
fn sent(declarations: &Declarations) -> (Vec<u8>, Declarations) {
    let mut meter = transfer::new(TransferLimits::default()).unwrap();
    let mut export = Export::new(&mut meter);
    let mut frozen = declarations.freeze(&mut export).unwrap();
    assert!(export.finish().unwrap().is_empty());
    let mut writer = Writer::new();
    frozen.put(&mut writer);
    let bytes = writer.finish().unwrap();
    let mut meter = transfer::new(TransferLimits::default()).unwrap();
    let mut input = Import {
        meter: &mut meter,
        locals: Vec::new(),
        depth: 0,
        moving: false,
    };
    let restored = Declarations::thaw(&mut frozen, &mut input).unwrap();
    (bytes, restored)
}

/// The text is the last field of a namespace, and `Debug` writes it.
fn text_of(namespace: &crate::decl::Namespace) -> String {
    let shown = alloc::format!("{namespace:?}");
    let at = shown.rfind(", text: ").unwrap();
    String::from(&shown[at + 8..shown.len() - 2])
}

#[test]
fn transfer_bytes_leave_out_the_text_and_a_restored_namespace_has_none() {
    let declarations = declared();
    let (bytes, restored) = sent(&declarations);
    let commands = declarations.commands.as_ref().unwrap();
    assert_eq!(
        text_of(commands),
        alloc::format!("{:?}", "# caf\u{e9}\r\npub run: Integer -> Integer")
    );
    assert_ne!(declarations, restored, "the text is part of equality");
    assert_eq!(text_of(restored.commands.as_ref().unwrap()), "\"\"");
    assert_eq!(text_of(&restored.prelude), "\"\"");
    assert_eq!(restored.modules.len(), declarations.modules.len());
    for module in &restored.modules {
        assert_eq!(text_of(module), "\"\"", "{}", module.name);
    }
    // The same bytes again: the text did not travel.
    assert_eq!(sent(&restored).0, bytes);
}
