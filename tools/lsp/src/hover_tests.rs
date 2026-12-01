use super::*;

#[test]
fn code_fences_outgrow_backticks_without_changing_markdown() {
    let card = Content {
        code: "pub f: (x: String = \"````\") -> String".into(),
        doc: Some(Documentation {
            source: Source::This,
            text: "**Prose**\n\n```fipe\nf \"````\"\n```".into(),
            links: Vec::new(),
            parameters: Vec::new(),
        }),
    };
    assert_eq!(
            card.markdown(&|_, _| None),
            "`````fipe\npub f: (x: String = \"````\") -> String\n`````\n\n**Prose**\n\n```fipe\nf \"````\"\n```"
        );
}
