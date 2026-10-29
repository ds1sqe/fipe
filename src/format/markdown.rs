//! Soft prose wrapping; literal Markdown and executable examples stay byte-exact.
use crate::documentation;
use alloc::{string::String, vec::Vec};

pub(super) fn without_examples(body: &str) -> String {
    let document = documentation::parse_body(body);
    let mut prose = String::new();
    let mut end = 0;
    for example in document.examples {
        prose.push_str(&body[end..example.span.start]);
        if !prose.is_empty() && !prose.ends_with("\n\n") {
            prose.push('\n');
        }
        end = example.span.end;
    }
    prose.push_str(&body[end..]);
    String::from(prose.trim_matches('\n'))
}

fn plain_start(line: &str) -> bool {
    !line.starts_with(char::is_whitespace)
        && !line.starts_with([
            '#', '>', '-', '*', '+', '|', '~', '!', '<', '=', '_',
        ])
        && !line
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
        && !line.starts_with("```")
}

fn plain(line: &str) -> bool {
    !line.is_empty()
        && plain_start(line)
        && !line.ends_with("  ")
        && !line.ends_with('\\')
        && !line.contains('\t')
        && !line.contains('|')
        && !line.contains("]:")
        && !line.contains("  ")
}

fn protected(body: &str) -> bool {
    // shortcut: raw HTML and fences keep the whole body exact until block parsing exists.
    body.contains('<')
        || body.lines().any(|line| {
            let line = line.trim_start();
            line.starts_with("```") || line.starts_with("~~~")
        })
}

fn words(line: &str) -> Vec<&str> {
    let code = documentation::code_spans(line.as_bytes());
    let (links, _) = documentation::markdown_links(line.as_bytes(), &code);
    let protected = |at| {
        code.iter().any(|span| span.start <= at && at < span.end)
            || links.iter().any(|(start, end)| *start <= at && at < *end)
    };
    let mut words = Vec::new();
    let mut start = 0;
    for (at, character) in line.char_indices() {
        // Keep each new row plain, including its start and hard-break-sensitive end.
        if character == ' '
            && !protected(at)
            && plain_start(&line[at + 1..])
            && !line[..at].ends_with('\\')
        {
            if at > start {
                words.push(&line[start..at]);
            }
            start = at + 1;
        }
    }
    if start < line.len() {
        words.push(&line[start..]);
    }
    words
}

/// Normalize only ordinary paragraph soft breaks; all structural lines stay exact.
pub(super) fn canonical(body: &str) -> String {
    if protected(body) {
        return String::from(body);
    }
    let mut normalized = String::new();
    let mut previous_plain = false;
    for (row, line) in body.split('\n').enumerate() {
        let current_plain = plain(line);
        if row > 0 {
            normalized.push(if previous_plain && current_plain {
                ' '
            } else {
                '\n'
            });
        }
        normalized.push_str(line);
        previous_plain = current_plain;
    }
    normalized
}

pub(super) fn requirement(body: &str) -> usize {
    let protected = protected(body);
    body.split('\n')
        .map(|line| {
            if !protected && plain(line) {
                words(line)
                    .iter()
                    .map(|word| word.chars().count())
                    .max()
                    .unwrap_or(0)
            } else {
                line.chars().count()
            }
        })
        .max()
        .unwrap_or(0)
}

pub(super) fn wrap(body: &str, width: usize, first_prefix: usize) -> String {
    if protected(body) {
        return String::from(body);
    }
    let mut rows: Vec<String> = Vec::new();
    let mut paragraph = String::new();
    let flush = |paragraph: &mut String, rows: &mut Vec<String>| {
        if paragraph.is_empty() {
            return;
        }
        let mut line = String::new();
        let mut length: usize = 0;
        let mut capacity = width.saturating_sub(if rows.is_empty() {
            first_prefix
        } else {
            0
        });
        for word in words(paragraph) {
            let size = word.chars().count();
            if length > 0
                && length.saturating_add(1).saturating_add(size) > capacity
            {
                rows.push(core::mem::take(&mut line));
                length = 0;
                capacity = width;
            }
            if length > 0 {
                line.push(' ');
                length += 1;
            }
            line.push_str(word);
            length += size;
        }
        rows.push(line);
        paragraph.clear();
    };
    for line in body.split('\n') {
        if plain(line) {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(line);
        } else {
            flush(&mut paragraph, &mut rows);
            rows.push(String::from(line));
        }
    }
    flush(&mut paragraph, &mut rows);
    rows.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{requirement, words, wrap};

    #[test]
    fn unsafe_breaks_form_shared_width_units() {
        let prose = "alpha *beta #gamma ___ - 123 end\\ next";
        assert_eq!(
            words(prose),
            ["alpha *beta #gamma ___ - 123", "end\\ next"]
        );
        assert_eq!(requirement(prose), 28);
        assert_eq!(
            wrap(prose, 28, 0),
            "alpha *beta #gamma ___ - 123\nend\\ next"
        );
        assert_eq!(wrap("alpha *beta gamma", 12, 0), "alpha *beta\ngamma");
        assert_eq!(
            wrap("alpha beta\\ gamma delta", 12, 0),
            "alpha\nbeta\\ gamma\ndelta"
        );
    }
}
