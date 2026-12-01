use super::*;

fn refused(args: &[&str]) -> (u8, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    repl(&args).unwrap_err()
}

/// Each refusal comes before the REPL reads anything.
#[test]
fn repl_profile_options_are_refused_as_run_refuses_them() {
    assert_eq!(
        refused(&["--no-args"]),
        (2, "fipe: --no-args needs --host-profile standard".into())
    );
    assert_eq!(
        refused(&["--host-profile", "none", "--no-args"]),
        (
            2,
            "fipe: script arguments are not accepted with \
                 --host-profile none"
                .into()
        )
    );
    assert_eq!(
        refused(&["--host-profile", "standard", "--allow-write", "."]),
        (
            2,
            "fipe: --allow-write is not accepted with \
                 --host-profile standard"
                .into()
        )
    );
    let (code, message) = refused(&["--host-profile", "other"]);
    assert_eq!(code, 2);
    assert!(message.starts_with("--host-profile takes"), "{message}");
}
