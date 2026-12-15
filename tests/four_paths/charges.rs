//! Preparation charges for field access and default receivers.

use super::*;

// Oracles from the isolated parent before chain receiver collection.
type PreparationCharge = (usize, usize, usize, u64);
type FieldChargeCase = (
    &'static [&'static str],
    &'static [PreparationCharge],
    PreparationCharge,
);
const FIELD_ACCESS_CHARGES: &[FieldChargeCase] = &[
    (
        &[
            "type P { x: Integer, y: Integer }",
            "p = P 3 4",
            "p.x + p.y",
        ],
        &[
            (140_259, 140_395, 294, 2_603_362),
            (12_884, 13_072, 17, 164_496),
            (248, 422, 0, 16_503),
        ],
        (153_160, 153_380, 311, 2_752_716),
    ),
    (
        &[
            "type I { n: Integer }",
            "type O { i: I }",
            "o = O (I 7)",
            "o.i.n",
        ],
        &[
            (140_257, 140_392, 294, 2_603_294),
            (43, 176, 0, 15_500),
            (11_228, 11_408, 14, 133_082),
            (220, 367, 0, 16_372),
        ],
        (151_464, 151_655, 308, 2_721_132),
    ),
    (
        &[
            "type P: Eq { x: Integer }",
            "impl P: Eq { eq = self other => True }",
            "type H: Eq { p: P }",
            "a = H (P 8)",
            "b = H (P 9)",
            "a.p == b.p",
        ],
        &[
            (140_262, 140_395, 294, 2_603_341),
            (4760, 4896, 5, 58_483),
            (116, 250, 0, 15_916),
            (11_286, 11_473, 14, 133_402),
            (334, 528, 0, 17_026),
            (385, 594, 0, 17_146),
        ],
        (157_958, 158_250, 316, 2_796_210),
    ),
    (
        &["type P: Show { x: Integer }", "p = P 8", "p.show.len"],
        &[
            (140_262, 140_395, 294, 2_603_353),
            (11_197, 11_367, 14, 132_924),
            (9714, 9941, 10, 102_355),
        ],
        (162_660, 162_939, 321, 2_838_594),
    ),
    (
        &[
            "use host",
            "type Leaf: Default { n: Integer = (host.sentinel 5) }",
            "type H: Default { leaf: Leaf, k: Integer = 2 }",
            "h = H (Leaf 1) 3",
            "t = True",
            "(h.leaf.n, t.default)",
        ],
        &[
            (140_212, 140_351, 293, 2_603_051),
            (9516, 9652, 12, 101_598),
            (151, 286, 0, 16_387),
            (3575, 3770, 6, 79_595),
            (4918, 5069, 5, 59_242),
            (320, 491, 0, 16_990),
        ],
        (157_926, 158_185, 316, 2_796_287),
    ),
    (
        &[
            "type P { x: Integer, y: Integer }",
            "p = P 3 4",
            "(p.x, p.y)",
        ],
        &[
            (140_259, 140_395, 294, 2_603_362),
            (12_884, 13_072, 17, 164_496),
            (227, 396, 0, 16_438),
        ],
        (153_139, 153_354, 311, 2_752_651),
    ),
    (
        &[
            "type Leaf { n: Integer }",
            "type Inner { leaf: Leaf }",
            "type Outer { inner: Inner }",
            "o = Outer (Inner (Leaf 7))",
            "o.inner.leaf.n",
        ],
        &[
            (140_257, 140_392, 294, 2_603_315),
            (43, 176, 0, 15_570),
            (53, 184, 0, 15_666),
            (11_259, 11_449, 14, 133_356),
            (254, 407, 0, 16_634),
        ],
        (151_500, 151_707, 308, 2_721_630),
    ),
    (
        &[
            "type P { x: Integer }",
            "p = P 7",
            "get = u => p.x",
            "get ()",
        ],
        &[
            (140_257, 140_392, 294, 2_603_294),
            (11_197, 11_367, 14, 132_917),
            (228, 404, 0, 16_432),
            (273, 465, 0, 16_541),
        ],
        (151_513, 151_746, 308, 2_721_277),
    ),
    (
        &[
            "type P { x: Integer }",
            "items = [P 7]",
            "[p] = items",
            "p.x",
        ],
        &[
            (140_257, 140_392, 294, 2_603_294),
            (11_212, 11_398, 14, 133_030),
            (226, 397, 0, 16_430),
            (218, 368, 0, 16_365),
        ],
        (151_482, 151_702, 308, 2_721_211),
    ),
    (
        &[
            "type P { default: Integer, x: Integer }",
            "p = P 13 7",
            "p.default + p.x",
        ],
        &[
            (140_259, 140_395, 294, 2_603_398),
            (12_884, 13_072, 17, 164_513),
            (248, 422, 0, 16_546),
        ],
        (153_160, 153_380, 311, 2_752_787),
    ),
];

const UNAFFECTED_DEFAULT_CHARGES: &[FieldChargeCase] = &[
    (
        &["a = 3", "b = a * 4 + 1", "b - 2"],
        &[
            (151_391, 151_547, 308, 2_720_591),
            (284, 507, 0, 16_776),
            (302, 500, 0, 16_750),
        ],
        (156_558, 156_838, 317, 2_815_816),
    ),
    (
        &["k = 3", "f = x => x + k", "f 4"],
        &[
            (151_391, 151_547, 308, 2_720_591),
            (305, 618, 0, 16_840),
            (369, 740, 0, 17_836),
        ],
        (153_255, 153_647, 311, 2_753_627),
    ),
    (
        &["t = True", "t.default"],
        &[(144_925, 145_064, 298, 2_645_894), (102, 234, 0, 15_709)],
        (144_952, 145_099, 298, 2_646_039),
    ),
];

#[test]
fn session_field_access_keeps_preparation_charges() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
        )
        .unwrap();
    for &(entries, expected_session, expected_script) in FIELD_ACCESS_CHARGES
        .iter()
        .chain(UNAFFECTED_DEFAULT_CHARGES)
    {
        let mut session = CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let charges = |code: &Executable| {
            let c = code.preparation_charges();
            (c.nodes, c.edges, c.members, c.work)
        };
        for (entry, expected) in entries.iter().zip(expected_session) {
            let Outcome::Done(report) = session.line(entry) else {
                panic!("no file modules")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            assert_eq!(
                charges(&report.into_executable().unwrap()),
                *expected,
                "{entry}"
            );
        }
        let report = Executable::check_script(
            &entries.join("\n"),
            "audit",
            Vec::new(),
            &declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        assert_eq!(
            charges(&report.into_executable().unwrap()),
            expected_script,
            "{entries:?}"
        );
    }
}
