use super::*;
use fipe_base::token::Span;
use fipe_value::value::Reason;

#[test]
fn the_std_host_source_can_be_omitted_beside_a_file_of_the_same_name() {
    let tables = Tables {
        namespaces: vec!["commands".into(), "commands".into()],
        modules: vec![fipe_hir::hir::Module {
            namespace: 1,
            label: "commands".into(),
            lines: vec![],
        }],
        ..Tables::default()
    };
    let (_, commands) = crate::sources()[0];
    let start = commands.find('\n').unwrap() + 1;
    let fault = Fault {
        namespace: 0,
        span: Span { start, end: start },
        reason: Reason::Budget,
    };
    let sources = [("commands".into(), "pub n = 1".into())];
    assert!(located(&fault, &tables, &sources)
        .starts_with("fault in commands at 2:1:"));
    let supplied =
        [("commands".into(), "\n".repeat(start)), sources[0].clone()];
    let at = format!("fault in commands at {}:1:", start + 1);
    assert!(located(&fault, &tables, &supplied).starts_with(&at));
}
