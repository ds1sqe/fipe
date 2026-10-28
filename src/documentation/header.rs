use super::{closes, head, opens, Kind, Text};
use crate::token::Span;
use alloc::{string::String, vec::Vec};

/// The spelling used to attach a header body, before checking actual parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParameterTarget {
    Named(String),
    Slot(usize),
}

/// The original parameter documentation presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterStyle {
    Entries,
    Staircase,
    StaircaseNamed,
    Beside,
}

/// A header body with original source mappings; invalid attachments retain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterDocumentation {
    pub target: ParameterTarget,
    pub style: ParameterStyle,
    pub text: Text,
    pub span: Span,
}

/// Decode only an already validated block in an actual lambda header.
pub fn header(raw: &Text) -> Vec<ParameterDocumentation> {
    let mut result: Vec<ParameterDocumentation> = Vec::new();
    let mut named = None;
    let mut fence = None;
    for line in &raw.lines {
        let raw = &raw.text[line.text.start..line.text.end];
        let (depth, prefix, quoted) = row(raw);
        let mut payload = &raw[prefix..];
        let parameter = (!quoted && fence.is_none())
            .then(|| head(payload))
            .flatten()
            .and_then(|(kind, body)| match kind {
                Kind::Parameter(name) => Some((name, body)),
                Kind::Return => None,
            });
        let named = *named.get_or_insert_with(|| parameter.is_some());
        let target = if named {
            parameter.map_or_else(
                || result.last().map(|doc| doc.target.clone()),
                |(name, _)| Some(ParameterTarget::Named(String::from(name))),
            )
        } else {
            Some(ParameterTarget::Slot(depth))
        };
        let Some(target) = target else { continue };
        let new = result.last().is_none_or(|last| last.target != target)
            || (named && parameter.is_some());
        if new {
            result.push(ParameterDocumentation {
                target,
                style: if named {
                    ParameterStyle::StaircaseNamed
                } else {
                    ParameterStyle::Staircase
                },
                text: Text::default(),
                span: line.source,
            });
            fence = None;
        }
        let mut removed = prefix;
        if named {
            if let Some((_, body)) = parameter {
                removed += payload.len() - body.len();
                payload = body;
            }
        }
        if let Some((marker, length)) = fence {
            if super::unindent(payload)
                .is_some_and(|line| closes(line, marker, length))
            {
                fence = None;
            }
        } else if let Some((marker, length, _)) =
            super::unindent(payload).and_then(opens)
        {
            fence = Some((marker, length));
        }
        let current = result.last_mut().unwrap();
        current.text.push_line(
            payload,
            Span {
                start: line.source.start + removed,
                end: line.source.end,
            },
        );
        current.span.end = line.source.end;
    }
    result
}

fn row(raw: &str) -> (usize, usize, bool) {
    let bytes = raw.as_bytes();
    let mut at = 0;
    let mut depth = 0;
    loop {
        while matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        if bytes.get(at) != Some(&b'|') {
            break;
        }
        depth += 1;
        at += 1;
    }
    let quoted = bytes.get(at) == Some(&b'\\');
    (depth, at + usize::from(quoted), quoted)
}
