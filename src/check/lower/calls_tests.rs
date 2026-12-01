use crate::typed::files::FileCache;
extern crate std;
use super::*;

const MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\nf (host.arg ())\n";
const RECOVERABLE: &str = "pub type Tagged<T>: Integer where self < 10\npub type M<T> { pub token: T }\nimpl M { op: Tagged<T> -> (self: Self) -> Integer }\n";
const UNBOUND: &str = "pub type Tagged<T>: Integer where self < 10\npub type M { pub token: Integer }\nimpl M { op: Tagged<a> -> (self: Self) -> Integer }\n";

fn observe(header: &str, required: bool) {
    let mut declarations = crate::decl::Declarations::new();
    if let Err(errors) = declarations.module("methods", header) {
        std::println!("BINDER_HEADER required={required} errors={errors:?}");
        assert!(!required, "recoverable source must admit");
        return;
    }
    declarations
        .module("host", "pub after: () -> Integer\npub arg: () -> Integer\n")
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex(MAIN)).unwrap();
    let cache = FileCache::default();
    let checked = crate::check::stages(
        &module,
        &declarations,
        &[],
        None,
        &cache,
        crate::check::Options::default(),
        (usize::MAX, 0, None),
    );
    std::println!(
        "BINDER_CHECK required={required} diagnostics={:?}",
        checked.diagnostics
    );
    if !checked.diagnostics.is_empty() {
        assert!(!required, "recoverable source must check");
        return;
    }
    let typed = checked.typed.unwrap();
    let resolved = checked.resolved.unwrap();
    let mut index = super::super::Index::default();
    let Some(prepared) = index.prepare(
        (&module, Origin::This),
        resolved,
        typed,
        &declarations,
        &[],
        &cache,
    ) else {
        std::println!("BINDER_PREPARE required={required} ready=false");
        assert!(!required, "recoverable source dependencies must be ready");
        return;
    };
    let source = prepared.sources[0].clone();
    let row = source
        .typed
        .dispatch
        .iter()
        .find(|dispatch| dispatch.name == "op")
        .and_then(|dispatch| dispatch.rows.first())
        .expect("actual op row")
        .clone();
    std::println!("BINDER_TYPED required={required} home={:?} parameters_home={:?} receiver={:?} ty={:?} meanings={:?}",
            source.home, source.parameters_home, row.receiver, row.ty, row.meanings);
    let _unit = index.emit_prepared(prepared);
    let predicate = index.source_predicate(&source, &row.ty, &mut Vec::new());
    let receiver = index.source_ty(&source, &row.receiver);
    let call = MAIN.find("get (methods.M 7)").unwrap();
    let actual = source
        .typed
        .bound
        .get(&(call, call + "get (methods.M 7)".len()))
        .expect("actual receiving get call")
        .spots[0]
        .1
        .clone();
    let actual = index.source_ty(&source, &actual);
    let tables = index.store.tables();
    let member = tables
        .dispatch
        .iter()
        .position(|dispatch| dispatch.label == "op")
        .unwrap();
    let selected =
        crate::compile::dispatch::select(&tables, member, &actual, None)
            .expect("actual concrete receiver selects op");
    std::println!("BINDER_IR required={required} receiver={receiver:?} actual={actual:?} predicate={predicate:?} selected={selected:?}");
    if !required {
        return;
    }
    assert_predicate_uses_selected_receiver_binder(
        &tables, &receiver, &selected, &predicate, header,
    );
}

fn assert_predicate_uses_selected_receiver_binder(
    tables: &ir::Tables,
    receiver: &ir::Type,
    selected: &crate::compile::dispatch::Selected,
    predicate: &ir::Predicate,
    header: &str,
) {
    let ir::Type::Meaning { arguments, .. } = receiver else {
        panic!("generic owner receiver")
    };
    let [ir::Type::Parameter(parameter)] = arguments.as_slice() else {
        panic!("one real owner binder")
    };
    let actual_binding = selected
        .bindings
        .iter()
        .find(|(id, _)| id == parameter)
        .expect("predicate owner binder has selected actual");
    let ir::Type::Meaning {
        index: integer,
        arguments,
    } = &actual_binding.1
    else {
        panic!("Integer actual")
    };
    assert!(arguments.is_empty());
    assert_eq!(tables.meanings[*integer].label, "Integer");
    assert_eq!(
        tables.namespaces[tables.meanings[*integer].namespace],
        "prelude"
    );
    let mut pending = alloc::vec![predicate];
    let mut matching = 0;
    while let Some(predicate) = pending.pop() {
        match predicate {
            ir::Predicate::All(parts) | ir::Predicate::Any(parts) => {
                pending.extend(parts);
            }
            ir::Predicate::Not(inner) => pending.push(inner),
            ir::Predicate::Function { parameter, result } => {
                pending.extend([parameter.as_ref(), result.as_ref()]);
            }
            ir::Predicate::Test { index, meanings } => {
                let test = &tables.tests[*index];
                if tables.namespaces[test.namespace] == "methods"
                    && header.get(test.span.start..test.span.end)
                        == Some("self < 10")
                {
                    assert_eq!(meanings, &[ir::Type::Parameter(*parameter)]);
                    assert_eq!(
                        crate::compile::dispatch::substitute(
                            &meanings[0],
                            &selected.bindings
                        ),
                        actual_binding.1
                    );
                    matching += 1;
                }
            }
            ir::Predicate::Nonzero { .. } => {}
        }
    }
    assert!(
        matching > 0,
        "actual source predicate Test meaning uses receiver-owned binder"
    );
}

#[test]
fn declared_row_predicate_binder_metadata_probe() {
    observe(UNBOUND, false);
    observe(RECOVERABLE, true);
}
