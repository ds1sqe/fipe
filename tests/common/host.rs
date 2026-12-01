use fipe::decl::Declarations;

/// From `tests/decl.rs`.
pub fn host() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../fixtures/host/commands.fipe"))
        .unwrap();
    for (name, text) in [
        ("fs", include_str!("../fixtures/host/fs.fipe")),
        ("sys", include_str!("../fixtures/host/sys.fipe")),
        ("cli", include_str!("../fixtures/host/cli.fipe")),
        ("text", include_str!("../fixtures/host/text.fipe")),
    ] {
        declarations.module(name, text).unwrap();
    }
    declarations
}

/// From `tests/admission.rs`.
pub fn header(text: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("host", text).unwrap();
    declarations
}
