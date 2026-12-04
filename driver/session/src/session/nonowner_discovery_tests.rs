use super::*;
use crate::library::{self, Binding, Limits, Source};

#[test]
fn owner_rows_keep_raw_file_requests() {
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
            modules: 8,
            source_bytes: 1024,
        },
        &[Binding {
            owner: "owner",
            local: "zq",
            target: "target",
        }],
    )
    .unwrap();
    let session = Session::with_prepared(prepared);
    let module = crate::parse::parse(crate::lex::lex("use map.value")).unwrap();
    assert_eq!(
        session.source_imports(&module, Some("owner"), None),
        ["map"]
    );
}

#[test]
fn unrelated_rows_keep_raw_file_requests() {
    let prepared = library::prepare_bound(
        &[
            Source {
                name: "authority",
                text: "pub value = 1",
                dependencies: &[],
            },
            Source {
                name: "target",
                text: "pub value = 2",
                dependencies: &[],
            },
        ],
        &["authority"],
        &Declarations::new(),
        Limits {
            modules: 8,
            source_bytes: 1024,
        },
        &[Binding {
            owner: "authority",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let session = Session::with_prepared(prepared);
    let module = crate::parse::parse(crate::lex::lex("use map.value")).unwrap();
    for home in [None, Some("client")] {
        assert_eq!(session.source_imports(&module, home, None), ["map"]);
    }
}
