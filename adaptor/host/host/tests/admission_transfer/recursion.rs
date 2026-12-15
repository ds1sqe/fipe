//! Recursive code, nominal types and global cycles after transfer.

use super::*;

#[test]
fn recursive_nominal_results_and_global_value_cycles_execute_after_import() {
    for text in [
        "type Tree { Leaf(value: Integer), Branch(children: Vec<Tree>) }\ngrow: Integer -> Tree = n => if n == 0 { Leaf 7 } else { Branch [grow (n - 1)] }\ngrow",
        "type Link { pub run: Integer -> Integer }\nimpl Link { pub chain: Self = Link (n => if n == 0 { 1 } else { (Self.chain).run (n - 1) }) }\n(Link.chain).run",
    ] {
        let mut source = session();
        let mut machine = CheckedMachine::new(offers(), None);
        if text.contains("Link") {
            let prefix = text.rsplit_once('\n').unwrap().0;
            let Outcome::Done(Ok(initial)) = source.line(&format!("{prefix}\nLink.chain")) else { panic!("global initialization") };
            assert!(initial.diagnostics().is_empty(), "{:?}", initial.diagnostics());
            assert!(matches!(machine.run(initial.executable().unwrap(), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Record(_)))));
        }
        let entry = if text.contains("Link") { "(Link.chain).run" } else { text };
        let Outcome::Done(Ok(report)) = source.line(entry) else { panic!("checked recursive source") };
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let _ = machine.run(report.executable().unwrap(), RunLimits::default()).unwrap();
        let root = machine.retain_result().unwrap();
        let limits = TransferLimits { allocations: 256 * 1024 * 1024, ..TransferLimits::default() };
        let packet = machine.export(&root, limits).unwrap();
        let (mut destination, root) = unwrap_import(CheckedMachine::import(packet, offers(), None, limits));
        let outcome = destination.run_root(&root, Some(Value::Int(2)), RunLimits::default());
        let Outcome::Done(Ok(value)) = outcome.unwrap() else { panic!("recursive result") };
        if text.contains("Tree") {
            let Value::Record(branch) = value else { panic!("nominal branch") };
            assert_eq!(branch.constructor, 1);
            let Value::Seq(children) = &branch.fields[0] else { panic!("children") };
            assert!(matches!(&children[0], Value::Record(child) if child.constructor == 1));
        } else {
            assert_eq!(value, Value::Int(1));
        }
    }
}

#[test]
fn recursive_code_global_and_nominal_type_survive_snapshot() {
    let mut source = session();
    let code = code(&mut source, "type Tree { Leaf(value: Integer), Branch(children: Vec<Tree>) }\ndown: Integer -> Integer = n => if n == 0 { 0 } else { down (n - 1) }\n(down, Branch [Leaf 7])");
    let mut machine = CheckedMachine::new(offers(), None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    let (machine, root) =
        unwrap_import(CheckedMachine::import(packet, offers(), None, limits));
    let rebuilt = machine.export(&root, limits).unwrap();
    assert_eq!(rebuilt.charges().bytes, charges.bytes);
    assert_eq!(rebuilt.charges().payload, charges.payload);
}
