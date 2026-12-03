use super::*;

#[test]
fn arena_names_are_checked_before_queries() {
    for position in ["expression", "pattern", "type", "label"] {
        let source = if position == "label" {
            "pub f: (value: Integer) -> Integer"
        } else {
            "pub f: Integer -> Integer = x => x"
        };
        let mut declarations = Declarations::new();
        declarations.module("host", source).unwrap();
        check(&declarations, &[], Limits::default()).unwrap();
        for empty_component in [false, true] {
            let mut changed = declarations.clone();
            let module = &mut changed.modules[0].module;
            let name = match position {
                "expression" => module
                    .expressions
                    .iter_mut()
                    .find_map(|e| match &mut e.kind {
                        ExprKind::Name(name) => Some(name),
                        _ => None,
                    })
                    .unwrap(),
                "pattern" => module
                    .patterns
                    .iter_mut()
                    .find_map(|p| match &mut p.kind {
                        PatternKind::Name(name) => Some(name),
                        _ => None,
                    })
                    .unwrap(),
                _ => module
                    .types
                    .iter_mut()
                    .find_map(|t| match &mut t.kind {
                        TypeKind::Named { name, .. } if position == "type" => {
                            Some(name)
                        }
                        TypeKind::Labeled { name, .. }
                            if position == "label" =>
                        {
                            Some(name)
                        }
                        _ => None,
                    })
                    .unwrap(),
            };
            let site = name.span;
            name.segments.clear();
            if empty_component {
                name.segments.push(String::new());
            }
            assert!(matches!(check(&changed, &[], Limits::default()),
                Err(Error::InvalidContract {module: 1, site: actual}) if actual == site));
        }
    }
}
