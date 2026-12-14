use super::{find, matches, wrap, Origin, MEMBERS};

/// Each external declaration of the std host has a row, and each row
/// serves a declared member. The profile binds them all.
#[test]
fn every_std_member_has_one_entry() {
    let checked_declarations = crate::checked_declarations();
    let mut keys = Vec::new();
    for source in checked_declarations.members() {
        let namespace = match &source.member.origin {
            Origin::Host(name) => name.clone(),
            Origin::Commands => String::from("commands"),
            _ => continue,
        };
        if !source.member.provider {
            continue;
        }
        let key = format!("{namespace}.{}", source.member.name);
        assert!(find(&key).is_some(), "no entry for {key}");
        keys.push(key);
    }
    // The three `read`s (`Src`, `Sink`, `Entry`) share one row.
    assert_eq!(keys.len(), 25, "{keys:?}");
    assert_eq!(keys.iter().filter(|key| *key == "commands.read").count(), 3);
    for member in MEMBERS {
        assert!(
            keys.iter().any(|key| key == member.key),
            "{} is undeclared",
            member.key
        );
    }
    crate::Host::profile(checked_declarations).expect("the std profile binds");
}

#[test]
fn a_pattern_matches_runs_and_single_bytes() {
    assert!(matches(b"*", b""));
    assert!(matches(b"*.conf", b"fipe.conf"));
    assert!(!matches(b"*.conf", b"fipe.confx"));
    assert!(matches(b"a?c", b"abc"));
    assert!(!matches(b"a?c", b"ac"));
}

#[test]
fn wrapping_breaks_at_words_and_keeps_line_feeds() {
    assert_eq!(wrap("aa bb cc", 5), "aa bb\ncc");
    assert_eq!(wrap("a\nb c\n", 72), "a\nb c\n");
    assert_eq!(wrap("toolongword x", 4), "toolongword\nx");
}
