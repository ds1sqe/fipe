extern crate std;
use super::*;
#[test]
fn public_fields_move_out_of_resolved() {
    // Compiles only while `Resolved` has no `Drop` (E0509 otherwise).
    let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
    let resolved = resolve(&module, &Declarations::new(), &[]).unwrap();
    let Resolved {
        documentation_links,
        references,
        exports,
        imports,
        ..
    } = resolved;
    assert!(documentation_links.is_empty() && imports.is_empty());
    drop((references, exports));
}
#[test]
fn deeply_nested_original_target_storage_drops_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut target = Target::Word;
            for n in 0..20_000 {
                target = if n % 2 == 0 {
                    Target::TypeMember {
                        ty: Box::new(target),
                        member: String::new(),
                    }
                } else {
                    Target::Members {
                        head: Box::new(target),
                        members: Vec::new(),
                    }
                };
            }
            let resolved = Resolved {
                context_owner: None,
                documentation_links: Vec::new(),
                references: Vec::new(),
                expressions: Targets(vec![Some(target)]),
                patterns: Targets(Vec::new()),
                types: Targets(Vec::new()),
                exports: Vec::new(),
                imports: Vec::new(),
                definitions: Vec::new(),
            };
            drop(resolved);
        })
        .unwrap()
        .join()
        .unwrap();
}
