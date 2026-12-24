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

/// A start does not check each library source alone, so this does: a
/// wrong source is found here and not by the first script that uses it.
#[test]
fn every_compiled_in_source_checks_alone() {
    for profile in [SourceProfile::Standard, SourceProfile::None] {
        let (sources, bindings) = compiled(profile).unwrap();
        let limits = library::Limits {
            modules: sources.len(),
            source_bytes: usize::MAX,
        };
        let declarations = profile.declarations();
        let full = library::prepare_bound(
            sources,
            &["std"],
            &declarations,
            limits,
            bindings,
        )
        .unwrap_or_else(|error| {
            panic!("{}", library_error(profile, sources, &error))
        });
        // A start uses this library, and `std` selects all of it.
        let used = profile.prepared().unwrap();
        assert!(used.sources().eq(full.sources()));
        assert_eq!(used.sources().count(), sources.len());
    }
}
