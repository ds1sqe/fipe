use crate::resolve::sources::Binding;
use crate::{
    decl::Declarations,
    library::{self, Limits, Source},
};

#[test]
fn owns_row_requires_exact_owner_equality() {
    let prepared = library::prepare_bound(
        &[
            Source {
                name: "owner",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "target",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["owner"],
        &Declarations::new(),
        Limits {
            modules: 2,
            source_bytes: 1024,
        },
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let context = prepared.context();
    assert!(context.owns_row(Some("owner")));
    for owner in [None, Some("owner.child"), Some("ownerx"), Some("own")] {
        assert!(!context.owns_row(owner), "{owner:?}");
    }
}
