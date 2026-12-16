use super::*;

#[test]
fn a_library_message_keeps_the_profile_and_the_source_site() {
    let sources = [Source {
        name: "std",
        text: "\n\npub x = )",
        dependencies: &[],
    }];
    let profile = SourceProfile::Standard;
    let limits = library::Limits {
        modules: 1,
        source_bytes: 128,
    };
    let error =
        library::prepare(&sources, &["std"], &profile.declarations(), limits)
            .unwrap_err();
    assert_eq!(
        library_error(profile, &sources, &error),
        "the Standard library: std:3:9: error[SYN002] syntax.expected: expected an expression"
    );
}
