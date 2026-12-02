use super::*;

#[test]
fn bound_base_and_nested_arguments_keep_both_nominal_contexts() {
    for (declaration_home, caller_home) in [
        (
            Origin::Host(alloc::string::String::from("host")),
            Origin::This,
        ),
        (
            Origin::This,
            Origin::Host(alloc::string::String::from("host")),
        ),
    ] {
        let mut index = Index::default();
        let formal = crate::types::Var(0);
        let argument = Type::named(
            Origin::This,
            "Caller",
            alloc::vec![Type::Rigid(alloc::string::String::from("a"))],
        );
        let actual = TypeInput {
            ty: &argument,
            home: &caller_home,
            parameters_home: &caller_home,
            bindings: &[],
        };
        let bindings = [(formal, actual)];
        index.gates.insert(
            TypeName {
                origin: caller_home.clone(),
                name: alloc::string::String::from("Caller"),
            },
            alloc::vec![0],
        );
        index.gates.insert(
            TypeName {
                origin: declaration_home.clone(),
                name: alloc::string::String::from("Wrapper"),
            },
            alloc::vec![1],
        );
        let base = Type::Var(formal);
        let direct = index.predicate_input(
            TypeInput {
                ty: &base,
                home: &declaration_home,
                parameters_home: &declaration_home,
                bindings: &bindings,
            },
            &mut Vec::new(),
        );
        let expected_parameter = index
            .ty(&caller_home, &Type::Rigid(alloc::string::String::from("a")));
        assert_eq!(
            direct,
            hir::Predicate::All(alloc::vec![hir::Predicate::Test {
                index: 0,
                meanings: alloc::vec![expected_parameter]
            }])
        );
        let nested = Type::named(Origin::This, "Wrapper", alloc::vec![base]);
        let predicate = index.predicate_input(
            TypeInput {
                ty: &nested,
                home: &declaration_home,
                parameters_home: &declaration_home,
                bindings: &bindings,
            },
            &mut Vec::new(),
        );
        let expected_argument = index.ty(&caller_home, &argument);
        assert_eq!(
            predicate,
            hir::Predicate::All(alloc::vec![hir::Predicate::Test {
                index: 1,
                meanings: alloc::vec![expected_argument]
            }])
        );
    }
}
