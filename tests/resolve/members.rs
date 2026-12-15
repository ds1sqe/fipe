//! Dotted lookup, module members and private field access.

use super::*;

#[test]
fn dots_classify_modules_types_and_values() {
    let (text, parsed, resolved) = example("05-modules");
    assert_eq!(
        target(&text, &parsed, &resolved, "sys.lookup"),
        &value(Origin::Host("sys".into()), "lookup")
    );
    assert_eq!(
        target(&text, &parsed, &resolved, "fs.size"),
        &value(Origin::Host("fs".into()), "size")
    );
    let Target::Members { head, members } =
        target(&text, &parsed, &resolved, "e.name")
    else {
        panic!()
    };
    assert!(matches!(**head, Target::Local { .. }));
    assert_eq!(members, &["name"]);
    assert_eq!(
        target(&text, &parsed, &resolved, "Polar.from"),
        &Target::TypeMember {
            ty: Box::new(Target::Type {
                origin: Origin::File("geometry".into()),
                name: "Polar".into()
            }),
            member: "from".into()
        }
    );
    assert_eq!(
        target(&text, &parsed, &resolved, "Rd<fs>"),
        &value(Origin::Commands, "Rd")
    );
    assert_eq!(resolved.exports.len(), 2);

    let (parsed, resolved) = ok("fs = 1\nfs.list");
    let Entry::Line(id) = parsed.entries[1] else {
        panic!()
    };
    let Target::Members { head, .. } = resolved.expr(id).unwrap() else {
        panic!()
    };
    assert!(matches!(**head, Target::Local { .. }));

    let (parsed, resolved) = ok("type P { x: I64 }\nimpl P { f = self => self.x }\nimpl P { show = self => show self.x }\nP.f\nP.show\nx: cli.Error = 1\nd = 4 | Rd<fs>");
    let text = "type P { x: I64 }\nimpl P { f = self => self.x }\nimpl P { show = self => show self.x }\nP.f\nP.show\nx: cli.Error = 1\nd = 4 | Rd<fs>";
    assert!(matches!(
        target(text, &parsed, &resolved, "P.show"),
        Target::TypeMember { .. }
    ));
    let source = Source::new(text);
    let mut kinds = Vec::new();
    for entry in &parsed.entries {
        let Entry::Line(id) = entry else { continue };
        if let ExprKind::Bind {
            annotation: Some(a),
            ..
        } = &parsed.expr(*id).unwrap().kind
        {
            kinds.push((
                source.slice(parsed.ty(*a).unwrap().span),
                resolved.ty(*a).cloned(),
            ));
        }
    }
    assert_eq!(
        kinds,
        [(
            Some("cli.Error"),
            Some(Target::Type {
                origin: Origin::Host("cli".into()),
                name: "Error".into()
            })
        )]
    );
    let ExprKind::Bind { value, .. } = &parsed
        .expr(match parsed.entries.last().unwrap() {
            Entry::Line(id) => *id,
            Entry::Item(_) => panic!(),
        })
        .unwrap()
        .kind
    else {
        panic!()
    };
    let ExprKind::Pipe { right, .. } = &parsed.expr(*value).unwrap().kind
    else {
        panic!()
    };
    let ExprKind::Instance { arguments, .. } =
        &parsed.expr(*right).unwrap().kind
    else {
        panic!()
    };
    assert_eq!(
        resolved.ty(arguments[0]),
        Some(&Target::Module(Origin::Host("fs".into())))
    );
}

#[test]
fn private_fields_are_located_outside_their_module() {
    let shapes = (
        "shapes".to_string(),
        module("pub type Point { pub x: I64, pub y: I64 = 0, len: U64 = 0 }\npub type Shape { Circle(r: F64), Rect(w: F64, hidden: F64) }\npub type Written { pub x: I64, secret: I64 = 0 }\nimpl Written { x => Self { x, secret: 1 } }"),
    );
    let files = [shapes];
    let check =
        |text: &str| -> Result<Resolved, Vec<(Reason, Option<String>)>> {
            let parsed = module(text);
            resolve(&parsed, &host(), &files).map_err(|errors| {
                errors
                    .into_iter()
                    .map(|e| {
                        (
                            e.reason,
                            Source::new(text).slice(e.span).map(str::to_string),
                        )
                    })
                    .collect()
            })
        };
    let private = |field: &str| Reason::PrivateField {
        field: field.into(),
    };
    assert_eq!(
        check("use shapes.Point\nPoint { x: 3, y: 4, len: 5 }").unwrap_err(),
        [(private("len"), Some("len".into()))]
    );
    assert_eq!(
        check("use shapes.Point\nPoint { x, len } = Point 1").unwrap_err(),
        [(private("len"), Some("len".into()))]
    );
    assert_eq!(
        check("use shapes.Point\nPoint { x: 3, nope: 1 }").unwrap_err(),
        [(Reason::UnknownField, Some("nope".into()))]
    );
    assert_eq!(
        check("use shapes.Point\nPoint 3 4 5").unwrap_err(),
        [(private("len"), Some("5".into()))]
    );
    assert_eq!(
        check("use shapes.Point\nPoint -len 5 3").unwrap_err(),
        [(private("len"), Some("-len".into()))]
    );
    // A sum constructor's fields are its payload, always visible.
    assert!(check("use shapes.Rect\nRect { w, hidden } = 1\nRect 1 2").is_ok());
    assert_eq!(
        check("use shapes.Rect\nRect { w, nope } = 1").unwrap_err(),
        [(Reason::UnknownField, Some("nope".into()))]
    );
    // A written constructor's spots are its own; a public field is fine.
    assert!(check("use shapes.Point shapes.Written\nPoint 3 4\nPoint -y 4 -x 3\nPoint { x: 1, y: 2 }\nWritten 1 2").is_ok());
    // Inside the module every field is visible.
    assert!(check("type P { pub x: I64, len: U64 = 0 }\nP { x: 1, len: 2 }\nP 1 2\nimpl P { f = self => Self { x: 1, len: 0 } }\nP { x, len } = P 1").is_ok());
    // Two definitions of one (type, name) collide, inherent or trait.
    let dup = check("type P { x: I64 }\nimpl P { show_x = self => 1 }\nimpl P { show_x = self => 2 }").unwrap_err();
    assert!(matches!(dup[0].0, Reason::Duplicate { .. }), "{dup:?}");
    assert!(check("type P { x: I64 }\ntype Q { y: I64 }\nimpl P { f = self => 1 }\nimpl Q { f = self => 2 }").is_ok());
}

const PRIMES: &str = "pub type Prime { pub n: U64 }
impl Prime {
    pub check: Prime -> Bool = self => self.n > 1,
    hidden: Prime -> Prime = self => self,
}
";

#[test]
fn a_module_s_type_names_its_members_through_the_module() {
    let text = "use primes\nprimes.Prime.check";
    let parsed = module(text);
    let files = [("primes".to_string(), module(PRIMES))];
    let resolved = resolve(&parsed, &host(), &files).unwrap();
    assert_eq!(
        target(text, &parsed, &resolved, "primes.Prime.check"),
        &Target::TypeMember {
            ty: Box::new(Target::Type {
                origin: Origin::File("primes".into()),
                name: "Prime".into(),
            }),
            member: "check".into(),
        }
    );
    // Outside its module a non-`pub` inherent member is private, not
    // unknown.
    for text in [
        "use primes\nprimes.Prime.hidden",
        "use primes.Prime\nPrime.hidden",
    ] {
        assert_eq!(
            unit_errors(text, &[("primes", PRIMES)]),
            [(
                Reason::PrivateMember {
                    member: "hidden".into()
                },
                text.lines().nth(1).map(Into::into)
            )],
            "{text}"
        );
    }
    // A member that does not exist at all is still unknown.
    assert_eq!(
        unit_errors("use primes.Prime\nPrime.nope", &[("primes", PRIMES)]),
        [(Reason::UnknownMember, Some("Prime.nope".into()))]
    );
}
