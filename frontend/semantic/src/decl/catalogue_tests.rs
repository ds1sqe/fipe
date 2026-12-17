use crate::decl::Declarations;
use fipe_base::error::{dcl, lex, syn};

#[test]
fn declaration_names_keep_each_error_on_its_own_line() {
    let plain = "Sam's \"π\"\\name";
    assert!(matches!(
        super::visible(plain),
        alloc::borrow::Cow::Borrowed(_)
    ));
    let name = "Sam's \"π\"\\name\u{2028}a\u{2029}b";
    let source = "1\n2";
    let errors = Declarations::new().module("fs", source).unwrap_err();
    let lines = super::diagnostics(name, source, &errors);
    let shown = r#"Sam's "π"\name\u{2028}a\u{2029}b"#;
    let message = "error[DCL006] decl.not-declaration: not a declaration or `name = value`";
    assert_eq!(
        lines,
        alloc::format!("{shown}:1:1: {message}\n{shown}:2:1: {message}")
    );
}

#[test]
fn declaration_causes_select_their_entries() {
    let mut declarations = Declarations::new();
    declarations.module("a", "pub b: Integer").unwrap();
    for (name, source, expected) in [
        ("A", "", &dcl::MODULE_NAME),
        ("a.b", "", &dcl::MODULE_CONFLICT),
        ("m", "f: (x: Integer) -> (x: Integer) -> ()", &dcl::SPOTS),
        ("m", "type V\nimpl V: Zero {}", &dcl::CLAIM_BLOCK),
        (
            "m",
            "##\n\n## - missing: x\nf: (x: U64) -> String",
            &dcl::UNKNOWN_DOC_SPOT,
        ),
        ("m", "x:", &syn::EXPECTED),
        ("m", "x = \"", &lex::UNTERMINATED_QUOTE),
        ("m", "1", &dcl::NOT_DECLARATION),
        ("m", "type resource T {}", &dcl::RESOURCE_FORM),
        ("m", "x = 1\nx = 2", &dcl::DUPLICATE),
        (
            "m",
            "type A { C }\ntype B { C }",
            &dcl::CONSTRUCTOR_COLLISION,
        ),
        ("m", "x = 10ms", &dcl::NOT_YET_CHECKED),
    ] {
        let errors = declarations.module(name, source).unwrap_err();
        assert_eq!(errors[0].reason.entry(), expected, "{errors:?}");
        assert_eq!(errors[0].reason.kind(), expected.kind);
        let (site, message) = errors[0].diagnostic(source);
        assert_eq!(site, (name == "m").then_some(errors[0].span));
        assert!(
            message.starts_with(&alloc::format!("{}", expected.label())),
            "{message}"
        );
    }
}

#[test]
fn claim_problem_names_the_stronger_prerequisites() {
    let text = "pub type Key where self.inspect: Integer\n\
                pub type Rd<T: Eq>\n\
                impl Rd<T>: Key { inspect: Eq T, Show T => (self: Self) -> Integer }";
    let errors = Declarations::new().module("fs", text).unwrap_err();
    assert_eq!(
        errors[0].diagnostic(text).1,
        "error[DCL004] decl.claim-block: invalid claim block: claim Key has stronger member prerequisites"
    );
}

#[test]
fn supplied_member_mismatches_compare_signatures() {
    for expected in ["Vec<Integer>", "[Integer; 3]"] {
        let text = alloc::format!(
            "type Key where Self.get: {expected}\ntype V\nimpl V: Key {{ get: [Integer; 2] }}"
        );
        let errors = Declarations::new().module("fs", &text).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].diagnostic(&text).1, alloc::format!(
            "error[DCL004] decl.claim-block: invalid claim block: expected {expected}, found [Integer; 2]"
        ));
    }
    let text = "pub type Key where self.inspect: Integer\n\
                pub type Rd<T: Eq>\n\
                impl Rd<T>: Key { inspect: Eq T => (self: Self) -> String }";
    let errors = Declarations::new().module("fs", text).unwrap_err();
    assert_eq!(errors.len(), 1);
    assert!(errors[0]
        .diagnostic(text)
        .1
        .ends_with("expected Integer, found String"));
}

#[test]
fn a_member_limit_in_another_file_points_to_the_local_claim() {
    let mut declarations = Declarations::new();
    declarations
        .module("fs", "\n\n\n\n\npub type Key where Self.get: Vec")
        .unwrap();
    let text = "type V\nimpl V: fs.Key { get: Vec<Integer> }";
    let errors = declarations.module("text", text).unwrap_err();
    assert!(errors[0].diagnostic(text).1.ends_with(
        "in the member limit of claim fs.Key: missing type arguments"
    ));
    for error in errors {
        assert_eq!(&text[error.span.start..error.span.end], &text[7..]);
    }
}

#[test]
fn repeated_and_extra_members_are_named_at_their_own_sites() {
    let text = "type V\nimpl V: Zero { zero: Self, first: Self, second: Self, zero: Self }";
    let errors = Declarations::new().module("fs", text).unwrap_err();
    assert_eq!(errors.len(), 3);
    for (error, name) in errors.iter().zip(["first", "second", "zero"]) {
        assert_eq!(error.span.start, text.rfind(name).unwrap());
        assert!(error
            .diagnostic(text)
            .1
            .contains(&alloc::format!("member `{name}`")));
    }
}

#[test]
fn errors_follow_source_order_across_checks() {
    let text = "1\ntype resource T {}\nx = 10ms";
    let errors = Declarations::new().module("fs", text).unwrap_err();
    assert_eq!(errors.len(), 3);
    for (error, id) in errors.iter().zip(["DCL006", "DCL007", "DCL010"]) {
        assert_eq!(error.reason.entry().id, id);
    }
}

#[test]
fn a_module_name_stays_on_one_line_in_both_places() {
    let name = "a\nb\t";
    let errors = Declarations::new().module(name, "").unwrap_err();
    assert_eq!(crate::decl::diagnostics(name, "", &errors),
        "a\\nb\\t: error[DCL001] decl.module-name: invalid host module name `a\\nb\\t`");
}

#[test]
fn inherited_limits_and_defaults_report_each_remote_cause_once() {
    for (definition, detail) in [
        (
            "pub type Base where Self.get: Vec\npub type Key: Base",
            "member limit of claim fs.Base",
        ),
        (
            "pub type Key<T=Vec> where Self.get: T",
            "type default of fs.Key",
        ),
        (
            "pub type Key<T: Vec> where Self.get: T",
            "declaration of fs.Key",
        ),
    ] {
        let mut declarations = Declarations::new();
        declarations.module("fs", definition).unwrap();
        let text = "type V\nimpl V: fs.Key<Integer> { get: Integer }";
        let source = if definition.contains("T: Vec") {
            text
        } else {
            "type V\nimpl V: fs.Key { get: Vec<Integer> }"
        };
        let errors = declarations.module("text", source).unwrap_err();
        let mut causes = errors.iter().filter(|error| {
            error
                .diagnostic(source)
                .1
                .ends_with("missing type arguments")
        });
        let error = causes.next().unwrap();
        let message = error.diagnostic(source).1;
        assert!(message.contains(detail), "{message}");
        assert_eq!(error.span.start, 7);
        assert!(causes.next().is_none());
    }
}

#[test]
fn arity_names_the_written_use_without_a_noun() {
    for (text, detail) in [
        (
            "type V\nimpl V: Zero<Integer> { zero: Self }",
            "Zero<Integer> has too many type arguments",
        ),
        (
            "type V\nimpl V: Zero { zero: String<Integer> }",
            "String<Integer> has too many type arguments",
        ),
    ] {
        let errors = Declarations::new().module("fs", text).unwrap_err();
        let expected = alloc::format!(
            "error[DCL004] decl.claim-block: invalid claim block: {detail}"
        );
        assert!(
            errors
                .iter()
                .any(|error| error.diagnostic(text).1 == expected),
            "{errors:?}"
        );
    }
}

#[test]
fn a_trial_preserves_the_owner_of_a_member_limit() {
    for (owner, signature, detail) in [
        (
            "pub type Key where Self.get: [Integer; T]",
            "fs.Key { get: Eq T => [Integer; 0] }",
            "expected a number argument",
        ),
        (
            "pub type Key<T: Vec> where Self.get: T",
            "fs.Key<T> { get: Eq T => T }",
            "missing type arguments",
        ),
        (
            "pub type Key where Self.get: Vec",
            "fs.Key { get: Eq T => U }",
            "missing type arguments",
        ),
    ] {
        let mut declarations = Declarations::new();
        declarations.module("fs", owner).unwrap();
        let text = alloc::format!("type V<T: Eq>\nimpl V<T>: {signature}");
        let errors = declarations.module("text", &text).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        let (site, message) = errors[0].diagnostic(&text);
        assert_eq!(site.unwrap().start, text.find("impl").unwrap());
        assert!(
            message.contains("fs.Key") && message.ends_with(detail),
            "{message}"
        );
    }
}

#[test]
fn an_owner_default_is_reported_once_at_the_first_direct_claim() {
    let a = "impl V: fs.A { get: Vec<Integer> }";
    let b = "impl V: fs.B { set: Integer }";
    for (first, second) in [(a, b), (b, a)] {
        let mut declarations = Declarations::new();
        declarations.module("fs", "pub type A<T=Vec> where Self.get: T\npub type B where Self.set: Integer").unwrap();
        let text = alloc::format!("type V\n{first}\n{second}\ntype W\nimpl W: fs.A {{ get: Vec<Integer> }}");
        let errors = declarations.module("text", &text).unwrap_err();
        let defaults: alloc::vec::Vec<_> = errors
            .iter()
            .map(|error| error.diagnostic(&text))
            .filter(|(_, message)| message.ends_with("missing type arguments"))
            .collect();
        assert_eq!(defaults.len(), 1, "{defaults:?}");
        assert_eq!(defaults[0].0.unwrap().start, text.find(a).unwrap());
        assert!(defaults[0]
            .1
            .ends_with("in the type default of fs.A: missing type arguments"));
    }
}

#[test]
fn repeated_visits_to_the_same_local_site_give_one_line() {
    for (text, detail) in [
        ("type Key<T=Vec> where Self.get: T\ntype V\nimpl V: Key { get: Vec<Integer> }", "missing type arguments"),
        ("type Key where Self.get: Vec\ntype Read: Key\ntype V\nimpl V: Read { get: Vec<Integer> }", "missing type arguments"),
        ("type V\nimpl V: Zero<Integer> { zero: Self }", "has too many type arguments"),
    ] {
        let errors = Declarations::new().module("fs", text).unwrap_err();
        assert_eq!(errors.iter().filter(|e| e.diagnostic(text).1.ends_with(detail)).count(), 1, "{errors:?}");
    }
}

#[test]
fn built_in_declarations_print_three_errors_in_source_order() {
    let text = "1\ntype resource T {}\nx = 10ms";
    let errors = Declarations::new().module("fs", text).unwrap_err();
    assert_eq!(crate::decl::diagnostics("fs", text, &errors),
        "fs:1:1: error[DCL006] decl.not-declaration: not a declaration or `name = value`\n\
         fs:2:15: error[DCL007] decl.resource-form: a resource type must be an opaque host declaration without base, members or limits\n\
         fs:3:5: error[DCL010] decl.not-yet-checked: a prefix or suffix is not yet checked");
}
