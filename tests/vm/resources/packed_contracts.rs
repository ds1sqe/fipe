//! Source and argument checks before packed member effects.
use super::*;

#[test]
fn resource_descriptive_source_and_target_cannot_authorize_a_member_effect() {
    use fipe::hir::Type;
    use fipe::value::Packed;
    let header = "pub type resource Rd<T>\npub give: Eq\npub after: () -> Bool\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    let source = "use csv\nordinary: Integer -> Integer = x => x\nkeep: csv.Rd<()> -> csv.Rd<()> = x => x\ntype Wrap<T>: Eq { value: T }\nimpl Wrap<a>: Eq { eq = other self => csv.after () }\nx: Eq = csv.give\nx == x";
    let program = program(header, source);
    let nominal = |label: &str, arguments| {
        let tables = program.tables.borrow();
        let index = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == label)
            .unwrap();
        Type::Meaning { index, arguments }
    };
    let rd = nominal("Rd", vec![Type::Unit]);
    let eq = nominal("Eq", vec![]);
    let wrap = nominal("Wrap", vec![rd.clone()]);
    for (source, target, valid) in [
        (nominal("Integer", vec![]), eq.clone(), true),
        (rd.clone(), eq, false),
        (Type::Unit, rd, false),
        (Type::Unit, wrap, false),
        (
            Type::Meaning {
                index: usize::MAX,
                arguments: vec![],
            },
            nominal("Eq", vec![]),
            false,
        ),
        (
            Type::Unit,
            Type::Meaning {
                index: usize::MAX,
                arguments: vec![],
            },
            false,
        ),
    ] {
        let mut machine = Machine::new(None);
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.run(&program)
        else {
            panic!("give request")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "give"
        );
        let description =
            Packed::from_data(source, target, &Value::Int(7)).unwrap();
        let outcome = machine.reply(
            &program,
            Reply::Value(Ok(Value::Packed(Rc::new(description)))),
        );
        if valid {
            let yes =
                fipe::value::Prelude::new(&program.tables.borrow()).bool(true);
            assert!(
                matches!(&outcome, Outcome::Done(Ok(value)) if value == &yes),
                "{outcome:?}"
            );
        } else {
            assert!(matches!(&outcome, Outcome::Done(Err(_))), "a descriptive label must fail before eq/after callbacks: {outcome:?}");
        }
    }
}

#[test]
fn resource_derived_record_and_structural_array_packs_preserve_full_sources() {
    let header = "pub type resource Rd<T>\npub open: Rd<()>\npub echo: Eq -> Eq\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    for (source, record) in [
        ("use csv\ntype Pair<T: Eq>: Eq { value: T }\ncsv.echo (Pair csv.open)", true),
        ("use csv\ncsv.echo [csv.open]", false),
    ] {
        let program = program(header, source);
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let alias = ResourceDomain::new().issue(&machine.pending_resource_type().unwrap(), Rc::from(&b"entry"[..]));
        let Outcome::Request(fipe::embed::Request::Call { declaration, arguments, .. }) = machine.reply(&program, Reply::Value(Ok(alias.clone()))) else { panic!("echo") };
        assert_eq!(program.tables.borrow().declarations[declaration].label, "echo");
        let [value @ Value::Packed(packed)] = arguments.as_slice() else { panic!("actual checked pack") };
        let fipe::hir::Type::Meaning { index, arguments } = packed.target_type() else { panic!("Eq target") };
        assert_eq!(program.tables.borrow().meanings[*index].label, "Eq");
        assert!(arguments.is_empty());
        let inner = if record {
            let fipe::hir::Type::Meaning { index, arguments } = packed.source_type() else { panic!("full Pair source") };
            assert_eq!(program.tables.borrow().meanings[*index].label, "Pair");
            assert_eq!(arguments.len(), 1);
            let Value::Record(payload) = packed.value() else { panic!("record payload") };
            assert_eq!(payload.fields.len(), 1);
            &payload.fields[0]
        } else {
            assert!(matches!(packed.source_type(), fipe::hir::Type::Array { .. }));
            let Value::Seq(payload) = packed.value() else { panic!("array payload") };
            assert_eq!(payload.len(), 1);
            &payload[0]
        };
        let (Value::Resource(actual), Value::Resource(original)) = (inner, &alias) else { panic!("genuine nested alias") };
        assert!(Rc::ptr_eq(actual, original));
        let outcome = machine.reply(&program, Reply::Value(Ok(value.clone())));
        assert!(matches!(&outcome, Outcome::Done(Ok(returned)) if returned == value), "{outcome:?}");
    }
}

/// A pack that holds a resource is compared with what it states as well, on
/// every layer.
#[test]
fn a_resource_pack_holds_what_it_states() {
    use fipe::value::{Packed, Reason, Record};
    let header = "pub type resource Rd<T>\npub open: Rd<()>\npub echo: Eq -> Eq\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    let source = "use csv\ntype Pair<T: Eq>: Eq { value: T }\nx: Eq = Pair csv.open\ncsv.echo (Pair x)";
    let program = program(header, source);
    let ends = |change: &dyn Fn(&Value) -> Value| {
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let alias = ResourceDomain::new().issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"entry"[..]),
        );
        let Outcome::Request(fipe::embed::Request::Call { arguments, .. }) =
            machine.reply(&program, Reply::Value(Ok(alias)))
        else {
            panic!("echo")
        };
        let changed = change(&arguments[0]);
        let before = machine.charged();
        let outcome = machine.reply(&program, Reply::Value(Ok(changed)));
        (outcome, machine.charged() - before)
    };
    let holding = |like: &Value, content: Value| {
        let Value::Packed(like) = like else {
            panic!("a packed value")
        };
        let (pack, _) = Packed::pack_current(
            like.source_type().clone(),
            like.target_type().clone(),
            content,
            &program.tables.borrow(),
            None,
        );
        Value::Packed(Rc::new(pack.unwrap()))
    };
    let field = |pack: &Value| {
        let Value::Packed(pack) = pack else {
            panic!("a packed value")
        };
        let Value::Record(record) = pack.value() else {
            panic!("a Pair")
        };
        (record.meaning, record.fields[0].clone())
    };
    let pair = |meaning, fields| {
        Value::Record(Rc::new(Record {
            meaning,
            constructor: 0,
            fields,
        }))
    };
    let (right, charged) = ends(&|value| {
        let (meaning, inner) = field(value);
        holding(value, pair(meaning, vec![inner]))
    });
    assert!(matches!(right, Outcome::Done(Ok(_))), "{right:?}");
    // The references of the inner layer are checked with the outer one.
    assert_eq!(charged, 118);
    let two = |value: &Value| {
        let (meaning, inner) = field(value);
        holding(value, pair(meaning, vec![inner.clone(), inner]))
    };
    let below = |value: &Value| {
        let (meaning, inner) = field(value);
        let alias = field(&inner).1;
        let inner = holding(&inner, Value::seq(vec![alias]));
        holding(value, pair(meaning, vec![inner]))
    };
    for change in [&two as &dyn Fn(&Value) -> Value, &below] {
        let (Outcome::Done(Err(fault)), _) = ends(change) else {
            panic!("the content is of another type")
        };
        assert_eq!(fault.reason, Reason::Host("the reply is not an Eq".into()));
    }
}

/// Data beside a resource, below one pack, and a resource below many: each
/// part is looked at by its own kind, and once.
#[test]
fn the_layers_beside_and_above_a_resource_are_looked_at_once() {
    use fipe::{
        value::{typework::Work, Prelude},
        vm::fits,
    };
    let header = "pub type resource Rd<T>\npub open: Rd<()>\npub echo: Eq -> Eq\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    let charge = |depth: usize, first: &str, both: &str| {
        let layers: Vec<_> = (0..depth)
            .map(|layer| format!("x{}: Eq = Pair x{layer}\n", layer + 1))
            .collect();
        let source = format!(
            "use csv\ntype Pair<T: Eq>: Eq {{ value: T }}\ntype Two: Eq {{ one: Eq, two: Eq }}\nx0: Eq = {first}\n{}x: Eq = x{depth}\ncsv.echo ({both})",
            layers.concat()
        );
        let program = program(header, &source);
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let alias = ResourceDomain::new().issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"entry"[..]),
        );
        let Outcome::Request(fipe::embed::Request::Call { arguments, .. }) =
            machine.reply(&program, Reply::Value(Ok(alias)))
        else {
            panic!("echo")
        };
        // The same check in a proof, which pays for it on its own meter.
        let Value::Packed(pack) = &arguments[0] else {
            panic!("a packed value")
        };
        let tables = program.tables.borrow();
        let work = Work::new(None);
        let entered = fits::inspect(
            &arguments[0],
            (pack.target_type(), true),
            &tables,
            &Prelude::new(&tables),
            &work,
            |_, _| Ok(()),
            |_, _, _| Ok(None),
        );
        assert_eq!(entered, Ok((true, false)));
        drop(tables);
        let before = machine.charged();
        let same = Reply::Value(Ok(arguments[0].clone()));
        let outcome = machine.reply(&program, same);
        assert!(matches!(outcome, Outcome::Done(Ok(_))), "{outcome:?}");
        [machine.charged() - before, work.spent()]
    };
    for (first, both) in [
        ("Pair 1", "Two x (Pair csv.open)"),
        ("Pair 1", "Two (Pair csv.open) x"),
        ("Pair csv.open", "x"),
        ("Pair csv.open", "Two x (Pair 1)"),
    ] {
        let [few, more, most] =
            [10, 20, 40].map(|depth| charge(depth, first, both));
        for price in 0..2 {
            let steps = [more[price] - few[price], most[price] - more[price]];
            assert_eq!(steps[1], 2 * steps[0], "{first}, {both}: {price}");
        }
    }
}

#[test]
fn resource_packed_phantom_indices_are_checked_before_static_wrapper_priority()
{
    use fipe::{hir::Type, value::Packed};
    let header = "pub type Key<T>: Eq\npub give: Key<Integer>\nimpl Key<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    let program = program(header, "use csv\nsame: Eq a => a -> a -> Bool = lhs rhs => lhs == rhs\nx = csv.give\nsame x x");
    let (key, integer, expected_eq) = {
        let tables = program.tables.borrow();
        let index = |label| {
            tables
                .meanings
                .iter()
                .position(|meaning| meaning.label == label)
                .unwrap()
        };
        let key = index("Key");
        let expected = tables.dispatch.iter().filter(|member| member.label == "eq").flat_map(|member| &member.rows).find_map(|row| {
            if matches!(row.receiver, Type::Meaning { index, .. } if index == key) {
                if let fipe::hir::Implementation::Declared(declaration) = row.target { return Some(declaration); }
            }
            None
        }).expect("Key's supplied eq row");
        (key, index("Integer"), expected)
    };
    let integer = Type::Meaning {
        index: integer,
        arguments: vec![],
    };
    let good_key = Type::Meaning {
        index: key,
        arguments: vec![integer.clone()],
    };
    let bad_key = Type::Meaning {
        index: key,
        arguments: vec![Type::Meaning {
            index: usize::MAX,
            arguments: vec![],
        }],
    };
    for (source, target, valid) in [
        (integer.clone(), good_key.clone(), true),
        (bad_key.clone(), good_key, false),
        (integer, bad_key, false),
    ] {
        let mut machine = Machine::new(None);
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.run(&program)
        else {
            panic!("give")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "give"
        );
        let value = Value::Packed(Rc::new(
            Packed::from_data(source, target, &Value::Int(7)).unwrap(),
        ));
        let outcome = machine.reply(&program, Reply::Value(Ok(value.clone())));
        if valid {
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("lawful own eq: {outcome:?}")
            };
            assert_eq!(declaration, expected_eq);
            assert_eq!(arguments, vec![value.clone(), value]);
            let yes =
                fipe::value::Prelude::new(&program.tables.borrow()).bool(true);
            assert!(
                matches!(machine.reply(&program, Reply::Value(Ok(yes.clone()))), Outcome::Done(Ok(returned)) if returned == yes)
            );
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Err(_))),
                "invalid phantom must refuse before own eq: {outcome:?}"
            );
        }
    }
}

#[test]
fn resource_packed_closed_field_contract_is_captured_before_request() {
    let header = "pub type Key: Eq\npub type Holder { pub item: Key }\npub type resource Rd<T>\npub open: Rd<()>\npub echo: Holder -> Holder\nimpl Rd<a>: Key { eq: Self -> (self: Self) -> Bool }";
    let source = "use csv\ntype Box { value: Integer }\nkeep: Box -> Box = x => x\ncsv.echo (csv.Holder csv.open)";
    let program = program(header, source);
    let mut machine = Machine::new(None);
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.run(&program)
    else {
        panic!("open")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "open"
    );
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"closed-field"[..]),
    );
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, Reply::Value(Ok(alias.clone())))
    else {
        panic!("Holder echo")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    let [value @ Value::Record(record)] = arguments.as_slice() else {
        panic!("checker-created Holder")
    };
    let [Value::Packed(packed)] = record.fields.as_slice() else {
        panic!("closed Key field must retain checked pack")
    };
    let (Value::Resource(actual), Value::Resource(original)) =
        (packed.value(), &alias)
    else {
        panic!("genuine alias")
    };
    assert!(Rc::ptr_eq(actual, original));
    {
        let mut tables = program.tables.borrow_mut();
        let holder = &tables.meanings[record.meaning];
        assert_eq!(holder.label, "Holder");
        assert!(
            holder.parameters.is_empty(),
            "Key must come from the closed field, not root arguments"
        );
        let key = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Key")
            .unwrap();
        let boxed = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Box")
            .unwrap();
        assert_eq!(
            packed.target_type(),
            &fipe::hir::Type::Meaning {
                index: key,
                arguments: vec![]
            }
        );
        assert!(tables.meanings[key].constructors.is_empty());
        tables.meanings[key].constructors =
            tables.meanings[boxed].constructors.clone();
    }
    let outcome = machine.reply(&program, Reply::Value(Ok(value.clone())));
    assert!(
        matches!(&outcome, Outcome::Done(Ok(returned)) if returned == value),
        "closed field association must use the request snapshot: {outcome:?}"
    );
}

#[test]
fn resource_packed_invalid_other_index_is_rejected_before_retained_own_eq() {
    use fipe::{hir::Type, value::Packed};
    let header = "pub type Key<T>: Eq\npub left: Key<Integer>\npub right: Key<Integer>\nimpl Key<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    let program =
        program(header, "use csv\nsame: Eq a => a -> a -> Bool = lhs rhs => lhs == rhs\nx = csv.left\ny = csv.right\nsame x y");
    let (integer, key, expected_eq) = {
        let tables = program.tables.borrow();
        let key = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Key")
            .unwrap();
        let integer = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Integer")
            .unwrap();
        let eq = tables.dispatch.iter().filter(|member| member.label == "eq").flat_map(|member| &member.rows).find_map(|row| {
            if matches!(row.receiver, Type::Meaning { index, .. } if index == key) {
                if let fipe::hir::Implementation::Declared(declaration) = row.target { return Some(declaration); }
            }
            None
        }).unwrap();
        (
            Type::Meaning {
                index: integer,
                arguments: vec![],
            },
            key,
            eq,
        )
    };
    let good = Type::Meaning {
        index: key,
        arguments: vec![integer.clone()],
    };
    let bad = Type::Meaning {
        index: key,
        arguments: vec![Type::Meaning {
            index: usize::MAX,
            arguments: vec![],
        }],
    };
    for (source, target, valid) in [
        (integer.clone(), good.clone(), true),
        (bad.clone(), good.clone(), false),
        (integer.clone(), bad, false),
    ] {
        let mut machine = Machine::new(None);
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.run(&program)
        else {
            panic!("left")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "left"
        );
        let left = Value::Packed(Rc::new(
            Packed::from_data(integer.clone(), good.clone(), &Value::Int(1))
                .unwrap(),
        ));
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.reply(&program, Reply::Value(Ok(left.clone())))
        else {
            panic!("right")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "right"
        );
        let right = Value::Packed(Rc::new(
            Packed::from_data(source, target, &Value::Int(2)).unwrap(),
        ));
        let outcome = machine.reply(&program, Reply::Value(Ok(right.clone())));
        if valid {
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("retained own eq: {outcome:?}")
            };
            assert_eq!(declaration, expected_eq);
            assert_eq!(arguments, vec![right, left]);
            let yes =
                fipe::value::Prelude::new(&program.tables.borrow()).bool(true);
            assert!(
                matches!(machine.reply(&program, Reply::Value(Ok(yes.clone()))), Outcome::Done(Ok(value)) if value == yes)
            );
        } else {
            assert!(matches!(outcome, Outcome::Done(Err(_))), "invalid OTHER metadata must not be passed to own eq: {outcome:?}");
        }
    }
}

#[test]
fn resource_packed_opened_eq_checks_other_source_before_unequal_shortcut() {
    use fipe::{hir::Type, value::Packed};
    let header = "pub type resource Rd<T>\npub left: Eq\npub right: Eq\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }";
    let source = "use csv\nkeep: csv.Rd<()> -> csv.Rd<()> = x => x\ntext: String -> String = x => x\ninteger: Integer -> Integer = x => x\nx = csv.left\ny = csv.right\nx == y";
    let program = program(header, source);
    let ty = |label: &str, arguments| {
        let tables = program.tables.borrow();
        Type::Meaning {
            index: tables
                .meanings
                .iter()
                .position(|meaning| meaning.label == label)
                .unwrap(),
            arguments,
        }
    };
    for valid in [true, false] {
        let mut machine = Machine::new(None);
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.run(&program)
        else {
            panic!("left")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "left"
        );
        let left = Value::Packed(Rc::new(
            Packed::from_data(
                ty("Integer", vec![]),
                ty("Eq", vec![]),
                &Value::Int(1),
            )
            .unwrap(),
        ));
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.reply(&program, Reply::Value(Ok(left)))
        else {
            panic!("right")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "right"
        );
        let (source, payload) = if valid {
            (ty("String", vec![]), Value::text("different"))
        } else {
            (ty("Rd", vec![Type::Unit]), Value::Int(7))
        };
        let right = Value::Packed(Rc::new(
            Packed::from_data(source, ty("Eq", vec![]), &payload).unwrap(),
        ));
        let outcome = machine.reply(&program, Reply::Value(Ok(right)));
        if valid {
            let no =
                fipe::value::Prelude::new(&program.tables.borrow()).bool(false);
            assert!(
                matches!(&outcome, Outcome::Done(Ok(value)) if value == &no),
                "valid different sources keep ordinary false: {outcome:?}"
            );
        } else {
            assert!(matches!(outcome, Outcome::Done(Err(_))), "active fake Rd source must fail before false or supplied eq: {outcome:?}");
        }
    }
}

#[test]
fn descriptive_reply_can_have_inconsistent_packed_layers() {
    use fipe::value::{Packed, Reason};
    let program = program(
        "pub give: Eq",
        "use csv\ny: Eq = 42\nx: Eq = csv.give\nx == y",
    );
    let nominal = |name: &str| hir::Type::Meaning {
        index: program
            .tables
            .borrow()
            .meanings
            .iter()
            .position(|m| m.label == name)
            .unwrap(),
        arguments: vec![],
    };
    let pack = |payload: &Value| {
        Value::Packed(Rc::new(
            Packed::from_data(nominal("Integer"), nominal("Eq"), payload)
                .unwrap(),
        ))
    };
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let reply = pack(&pack(&Value::Int(7)));
    let Outcome::Done(Err(fault)) =
        machine.reply(&program, Reply::Value(Ok(reply)))
    else {
        panic!("the inner target differs from the outer source")
    };
    assert_eq!(fault.reason, Reason::Host("the reply is not an Eq".into()));
}

/// A value of the run itself was compared where it came in, so a claim that
/// has a length as a sum costs no more inside a run.
#[test]
fn a_claim_with_a_sum_costs_nothing_more_inside_a_run() {
    let program = program(
        "pub type Key<T>: Show\npub type resource Rd<T>",
        "use csv
type R: csv.Key<[Integer; 3]> & Show { r: Integer }
impl R: Show { show = self => \"r\" }
type H<n>: Show { h: csv.Key<[Integer; n + 1]>, v: [Integer; n] }
impl H<n>: Show { show = self => show self.h }
mk: csv.Key<[Integer; n + 1]> -> [Integer; n] -> H<n> = k v => H k v
k: csv.Key<[Integer; 3]> = R 5
x: Show = mk k [1, 2]
show x",
    );
    let mut machine = Machine::new(None);
    let ended = machine.run(&program);
    assert_eq!(ended, Outcome::Done(Ok(Value::text("r"))));
    assert_eq!(machine.charged(), 1108);
}
