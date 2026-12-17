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
        (2, "fipe: error[CLI023] cli.no-args-sources: --no-args needs --host-profile standard".into())
    );
    assert_eq!(
        refused(&["--host-profile", "none", "--no-args"]),
        (
            2,
            "fipe: error[CLI022] cli.no-script-arguments: --no-args is not accepted with \
                 --host-profile none"
                .into()
        )
    );
    assert_eq!(
        refused(&["--host-profile", "standard", "--allow-write", "."]),
        (
            2,
            "fipe: error[CLI019] cli.allow-write: --allow-write is not accepted with \
                 --host-profile standard"
                .into()
        )
    );
    let (code, message) = refused(&["--host-profile", "other"]);
    assert_eq!(code, 2);
    assert!(
        message.starts_with("error[CLI008] cli.sources: --host-profile takes"),
        "{message}"
    );
}
