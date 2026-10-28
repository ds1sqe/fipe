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
    pub parameters: Vec<(Option<usize>, String, Self)>,
}

impl Documentation {
    pub fn parameter(&self, name: &str) -> Option<Self> {
        self.parameters
            .iter()
            .find(|(_, parameter, _)| parameter == name)
            .map(|(_, _, body)| body.clone())
    }

    pub fn parameter_at(&self, slot: usize) -> Option<Self> {
        self.parameters
            .iter()
            .find(|(parameter, _, _)| *parameter == Some(slot))
            .map(|(_, _, body)| body.clone())
    }

    pub fn labeled(mut self, name: &str) -> Self {
        let prefix = format!("- {name}: ");
        for (span, _) in &mut self.links {
            span.start += prefix.len()
                + 2 * self.text[..span.start]
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count();
            span.end += prefix.len()
                + 2 * self.text[..span.end]
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count();
        }
        self.text = prefix + &self.text.replace('\n', "\n  ");
        self
    }

    pub fn append(&mut self, other: &Self) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        let start = self.text.len();
        self.text.push_str(&other.text);
        self.links.extend(other.links.iter().map(|(span, place)| {
            (
                Span {
                    start: start + span.start,
                    end: start + span.end,
                },
                place.clone(),
            )
        }));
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
                parameters: Vec::new(),
            }),
        };
        assert_eq!(
            card.markdown(&|_, _| None),
            "`````fipe\npub f: (x: String = \"````\") -> String\n`````\n\n**Prose**\n\n```fipe\nf \"````\"\n```"
        );
    }
}
