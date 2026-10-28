//! Code cards and their attached Markdown, before client location checks.

use fipe::token::Span;

use crate::analysis::{Located, Source};

pub struct Content {
    pub code: String,
    pub doc: Option<Documentation>,
}

#[derive(Clone)]
pub struct Documentation {
    pub source: Source,
    pub text: String,
    pub links: Vec<(Span, Located)>,
}

impl Documentation {
    pub fn parameter(&self, name: &str) -> Option<Self> {
        let structure = fipe::documentation::parse(&self.text);
        let span = structure
            .entries
            .iter()
            .find(|entry| {
                entry.kind == fipe::documentation::Kind::Parameter(name)
            })?
            .span;
        Some(Self {
            source: self.source.clone(),
            text: self.text[span.start..span.end].to_string(),
            links: self
                .links
                .iter()
                .filter(|(link, _)| {
                    span.start <= link.start && link.end <= span.end
                })
                .map(|(link, place)| {
                    (
                        Span {
                            start: link.start - span.start,
                            end: link.end - span.start,
                        },
                        place.clone(),
                    )
                })
                .collect(),
        })
    }

    fn markdown(
        &self,
        destination: &impl Fn(&Source, &Located) -> Option<String>,
    ) -> String {
        let mut output = String::new();
        let mut at = 0;
        for (span, place) in &self.links {
            let Some(uri) = destination(&self.source, place) else {
                continue;
            };
            output.push_str(&self.text[at..span.end]);
            output.push_str("(<");
            output.push_str(&uri);
            output.push_str(">)");
            at = span.end;
        }
        output.push_str(&self.text[at..]);
        output
    }
}

impl Content {
    pub fn legacy(self) -> String {
        let mut output = String::new();
        if let Some(doc) = self.doc {
            for line in doc.text.lines() {
                output.push_str("## ");
                output.push_str(line);
                output.push('\n');
            }
        }
        output.push_str(&self.code);
        output
    }

    pub fn markdown(
        &self,
        destination: &impl Fn(&Source, &Located) -> Option<String>,
    ) -> String {
        let length = self
            .code
            .split(|ch| ch != '`')
            .map(str::len)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(3);
        let fence = "`".repeat(length);
        let mut output = format!("{fence}fipe\n{}\n{fence}", self.code);
        if let Some(doc) = &self.doc {
            if !doc.text.is_empty() {
                output.push_str("\n\n");
                output.push_str(&doc.markdown(destination));
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_fences_outgrow_backticks_without_changing_markdown() {
        let card = Content {
            code: "pub f: (x: String = \"````\") -> String".into(),
            doc: Some(Documentation {
                source: Source::This,
                text: "**Prose**\n\n```fipe\nf \"````\"\n```".into(),
                links: Vec::new(),
            }),
        };
        assert_eq!(
            card.markdown(&|_, _| None),
            "`````fipe\npub f: (x: String = \"````\") -> String\n`````\n\n**Prose**\n\n```fipe\nf \"````\"\n```"
        );
    }
}
