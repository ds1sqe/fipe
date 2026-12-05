#![cfg(unix)]

use fipe_host_runtime::work::{
    Context, Host, Limits, Progress, Refusal, Selection, TimeGroups,
};
use fipe_library::library::{time::SOURCES, Source};
use fipe_value::value::Value;

fn context(lines: usize) -> Context {
    let text = Box::leak(
        format!("pub n = 1\n{}", "# x\n".repeat(lines)).into_boxed_str(),
    );
    let sources = Box::leak(Box::new([
        SOURCES[0],
        SOURCES[1],
        Source {
            name: "big",
            text,
            dependencies: &[],
        },
    ]));
    let selection = Selection {
        time: Some(TimeGroups::default()),
        ..Selection::default()
    };
    Context::new(&selection, sources, "").unwrap()
}

#[test]
fn oversized_source_refusal_keeps_the_same_context_usable() {
    for lines in [250_000, 1_000_000, 4_000_000] {
        let mut context = context(lines);
        let mut host = Host::with_limits(Limits::default()).unwrap();
        let before = host.accounting().unwrap();
        if lines == 250_000 {
            let code = context.prepare("use big\nbig.n").unwrap();
            let (_, progress) =
                context.execute(&mut host, &code, None).unwrap();
            assert!(matches!(progress, Progress::Done(Ok(Value::Int(1)))));
        } else {
            assert_eq!(
                context.prepare("use big\nbig.n").err(),
                Some(Refusal::Source)
            );
        }
        for expected in [1, 2] {
            let code = context.prepare(&expected.to_string()).unwrap();
            let (_, progress) =
                context.execute(&mut host, &code, None).unwrap();
            assert!(
                matches!(progress, Progress::Done(Ok(Value::Int(actual))) if actual == expected)
            );
        }
        assert_eq!(host.accounting().unwrap(), before);
        assert_eq!(host.physical(), 0);
    }
}

#[test]
fn known_limitation_ordinary_diagnostic_retains_an_over_budget_source() {
    // Known limitation: a line typo skips producer validation of a valid file.
    // These refusals must change when cached-file admission is implemented.
    let mut context = context(1_000_000);
    let mut host = Host::with_limits(Limits::default()).unwrap();
    let before = host.accounting().unwrap();
    for source in ["use big\nmissing_name", "1", "1"] {
        assert_eq!(context.prepare(source).err(), Some(Refusal::Source));
        assert_eq!(host.accounting().unwrap(), before);
        assert_eq!(host.physical(), 0);
    }
    context.reset(&mut host).unwrap();
    let code = context.prepare("1").unwrap();
    let (_, progress) = context.execute(&mut host, &code, None).unwrap();
    assert!(matches!(progress, Progress::Done(Ok(Value::Int(1)))));
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(host.physical(), 0);
}
