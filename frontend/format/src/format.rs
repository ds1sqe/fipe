//! Formatting from the tokens and the comment spans, keeping the
//! author's line breaks.
//!
//! Each line is indented four spaces per bracket open at its start, and
//! a line that starts with a pipe continues the line above, one level
//! deeper. Within a line, tokens that touch keep touching, since
//! touching changes the reading (`f(x)`, `x.name`, `-c=1`), and any
//! other gap becomes one space; the gap before a comment is kept, so
//! aligned comments stay aligned. A doc keeps its text whole, trailing
//! spaces included, since in Markdown they break the line. A line that starts inside a token,
//! such as a quote across lines, or after a line join, is kept as
//! written. Trailing spaces go, and the file ends with one newline.
//!
//! A file whose lines end in CRLF keeps CRLF.
//!
//! A file with a lexical or syntax error is refused, and so is any
//! result whose tokens or touching differ from the input's.

use crate::lex::{lex, Lexed};
use crate::parse::parse;
use crate::token::{Kind, Span, Symbol};
use alloc::{
    string::{String, ToString},
    vec,
    vec::Vec,
};
use fipe_base::error::{cli, Entry};

mod documentation;
mod layout;
mod markdown;
mod options;
mod syntax;

pub use options::{BodyStyle, FieldStyle, Options, PipeStyle, SignatureStyle};

type Layout<T> = Result<T, (&'static Entry, &'static str)>;
type Diagnostic = (&'static Entry, Option<Span>, String);

/// What one item of a line is, for indentation and spacing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Open,
    Close,
    Pipe,
    Comment,
    Doc,
    Other,
}

/// A token or comment with its byte span.
#[derive(Clone, Copy, Debug)]
struct Item {
    start: usize,
    end: usize,
    class: Class,
}

/// The formatted text of `text`, or why it is refused.
///
/// # Errors
/// The text has a lexical or syntax error, or formatting would change
/// what it reads as.
pub fn format(text: &str) -> Result<String, &'static str> {
    format_with(text, Options::default())
}

/// Format Script syntax with explicit layouts, without resolving or running it.
///
/// ```
/// use fipe_format::format::{format_with, Options};
/// assert_eq!(format_with("n   =   3", Options::default()).unwrap(), "n = 3\n");
/// ```
///
/// # Errors
/// Syntax errors, invalid width, or any layout that would change parsed meaning.
pub fn format_with(
    text: &str,
    options: Options,
) -> Result<String, &'static str> {
    format_context(text, options, false).map_err(|(_, reason)| reason)
}

/// Format declaration input, using public labels for parameter documentation.
///
/// This selects an explicit input role; it does not load or validate a Host.
///
/// ```
/// use fipe_format::format::{format_declarations_with, Options};
/// let text = format_declarations_with("pub n:  Integer", Options::default());
/// assert_eq!(text.unwrap(), "pub n: Integer\n");
/// ```
///
/// # Errors
/// Syntax errors, invalid width, or a transformation changing code/doc meaning.
pub fn format_declarations_with(
    text: &str,
    options: Options,
) -> Result<String, &'static str> {
    format_context(text, options, true).map_err(|(_, reason)| reason)
}

/// Format a script, or declaration input when `declarations` is true.
/// This uses the same layouts as [`format_with`] and [`format_declarations_with`].
///
/// ```
/// use fipe_format::format::{format_with_diagnostics, Options};
/// let text = "x: =\ny: =\n";
/// let errors = format_with_diagnostics(text, Options::default(), false).unwrap_err();
/// assert_eq!(errors.len(), 2);
/// let (entry, span, detail) = &errors[1];
/// assert_eq!(entry.code, "syntax.expected");
/// assert_eq!(span.unwrap().start, 8);
/// assert_eq!(detail, "expected a type");
/// ```
///
/// # Errors
/// A bad width comes first. Source errors have the parser's order and byte
/// spans in `text`. A width or layout refusal has one entry without a span.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn format_with_diagnostics(
    text: &str,
    options: Options,
    declarations: bool,
) -> Result<String, Vec<Diagnostic>> {
    format_context(text, options, declarations).map_err(|(entry, _)| {
        // A layout may have moved documentation or changed line endings
        // before parsing. Only the original can give us source positions.
        if options.valid_width() {
            if let Err(errors) = parse(lex(text)) {
                return errors
                    .into_iter()
                    .map(|error| {
                        (
                            error.reason.entry(),
                            Some(error.span),
                            error.reason.to_string(),
                        )
                    })
                    .collect();
            }
        }
        vec![(entry, None, String::from(entry.summary))]
    })
}

#[deny(clippy::wildcard_enum_match_arm)]
fn format_context(
    text: &str,
    options: Options,
    declarations: bool,
) -> Layout<String> {
    if !options.valid_width() {
        return Err(options::WIDTH);
    }
    let Some(style) = options.docs else {
        return layouts(text, options);
    };
    let crlf = text.find('\n').is_some_and(|at| text[..at].ends_with('\r'));
    let lf = if crlf {
        text.replace("\r\n", "\n")
    } else {
        String::from(text)
    };
    let converted = documentation::convert(&lf, style, options, declarations)?;
    let formatted = layouts(&converted, options)?;
    // Restore documentation columns after ordinary whitespace normalization.
    let formatted =
        documentation::convert(&formatted, style, options, declarations)?;
    let formatted = if crlf {
        formatted.replace('\n', "\r\n")
    } else {
        formatted
    };
    let input_tokens = lex(text);
    let output_tokens = lex(&formatted);
    if documentation::lexemes(text, &input_tokens)
        != documentation::lexemes(&formatted, &output_tokens)
    {
        return Err((
            &cli::FORMAT_TOKENS,
            "formatting would change original token content",
        ));
    }
    Ok(formatted)
}

#[deny(clippy::wildcard_enum_match_arm)]
fn layouts(text: &str, options: Options) -> Layout<String> {
    let original = lex(text);
    let parsed = parse(original.clone())
        .map_err(|_| (&cli::FORMAT_LAYOUT, "the file has syntax errors"))?;
    let parsed = options.active().then_some(parsed);
    let crlf = text.find('\n').is_some_and(|at| text[..at].ends_with('\r'));
    let lf = if crlf {
        text.replace("\r\n", "\n")
    } else {
        String::from(text)
    };
    let mut formatted = format_lf(&lf)?;
    if options.active() {
        formatted = layout::format(&formatted, options)?;
    }
    if crlf {
        formatted = formatted.replace('\n', "\r\n");
    }
    let output = lex(&formatted);
    let reparsed = parse(output.clone()).map_err(|_| {
        (
            &cli::FORMAT_LAYOUT,
            "formatting would change what the file reads as",
        )
    })?;
    let preserved = parsed.map_or_else(
        || shape(&original) == shape(&output),
        |parsed| {
            content(&original) == content(&output)
                && syntax::shape(parsed) == syntax::shape(reparsed)
                && comments(text, &original) == comments(&formatted, &output)
        },
    );
    if !preserved {
        return Err((
            &cli::FORMAT_MEANING,
            "formatting would change what the file reads as",
        ));
    }
    Ok(formatted)
}

fn content(lexed: &Lexed) -> Vec<&Kind> {
    lexed
        .tokens
        .iter()
        .filter(|token| !matches!(token.kind, Kind::Newline | Kind::Eof))
        .map(|token| &token.kind)
        .collect()
}

fn comments<'a>(text: &'a str, lexed: &Lexed) -> Vec<&'a str> {
    lexed
        .comments
        .iter()
        .map(|span| text[span.start..span.end].trim_end())
        .collect()
}

/// The formatted text of `text`, whose lines end in LF.
#[deny(clippy::wildcard_enum_match_arm)]
fn format_lf(text: &str) -> Layout<String> {
    let lexed = lex(text);
    if !lexed.errors.is_empty() {
        return Err((&cli::FORMAT_LAYOUT, "the file has syntax errors"));
    }
    Ok(lines(text, &items(&lexed), &[]))
}

/// The tokens and comments of `lexed`, in source order.
fn items(lexed: &Lexed) -> Vec<Item> {
    let mut items: Vec<Item> = lexed
        .tokens
        .iter()
        .filter(|token| !matches!(token.kind, Kind::Newline | Kind::Eof))
        .map(|token| Item {
            start: token.span.start,
            end: token.span.end,
            class: class(&token.kind),
        })
        .collect();
    items.extend(lexed.comments.iter().map(|span| Item {
        start: span.start,
        end: span.end,
        class: Class::Comment,
    }));
    items.sort_by_key(|item| item.start);
    items
}

const fn class(kind: &Kind) -> Class {
    match kind {
        Kind::Symbol(Symbol::LParen | Symbol::LBrace | Symbol::LBracket) => {
            Class::Open
        }
        Kind::Symbol(Symbol::RParen | Symbol::RBrace | Symbol::RBracket) => {
            Class::Close
        }
        Kind::Symbol(
            Symbol::Pipe
            | Symbol::PipeGood
            | Symbol::PipeBad
            | Symbol::Or
            | Symbol::And,
        ) => Class::Pipe,
        Kind::Doc(_) => Class::Doc,
        _ => Class::Other,
    }
}

/// The text of `text` laid out line by line from its `items`.
fn lines(text: &str, items: &[Item], bodies: &[crate::token::Span]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth: usize = 0;
    let mut next = 0;
    let mut start = 0;
    let mut joined = false;
    while start <= text.len() {
        let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
        let line = &text[start..end];
        let inside = items
            .iter()
            .any(|item| item.start < start && start < item.end);
        let first = next;
        while next < items.len() && items[next].start < end {
            next += 1;
        }
        let on_line = &items[first..next];
        if inside || joined {
            out.push_str(trim_line(line, on_line));
        } else if let Some(head) = on_line.first() {
            if line[..head.start - start].trim().is_empty() {
                let mut level = depth
                    + bodies
                        .iter()
                        .filter(|span| {
                            (span.start..span.end).contains(&head.start)
                        })
                        .count();
                if head.class == Class::Close {
                    level = level.saturating_sub(1);
                }
                if head.class == Class::Pipe {
                    level += 1;
                }
                out.push_str(&"    ".repeat(level));
                out.push_str(&body(text, on_line, end));
            } else {
                out.push_str(trim_line(line, on_line));
            }
        }
        for item in on_line {
            match item.class {
                Class::Open => depth += 1,
                Class::Close => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        joined =
            !inside_comment(on_line, end) && line.trim_end().ends_with('\\');
        if end == text.len() {
            break;
        }
        out.push('\n');
        start = end + 1;
    }
    let trimmed = out.trim_end_matches('\n').len();
    out.truncate(trimmed);
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn trim_line<'a>(line: &'a str, items: &[Item]) -> &'a str {
    if items.iter().any(|item| item.class == Class::Doc) {
        line
    } else {
        line.trim_end()
    }
}

/// Whether the line's last item is a comment reaching its end, so a
/// final backslash is the comment's and joins nothing.
fn inside_comment(on_line: &[Item], end: usize) -> bool {
    on_line.last().is_some_and(|item| {
        matches!(item.class, Class::Comment | Class::Doc) && item.end >= end
    })
}

/// The items of one line with their gaps laid out, ending at `end`.
fn body(text: &str, on_line: &[Item], end: usize) -> String {
    let mut body = String::new();
    for (index, item) in on_line.iter().enumerate() {
        if index > 0 {
            let gap = &text[on_line[index - 1].end..item.start];
            let comment = matches!(item.class, Class::Comment | Class::Doc);
            if comment || !gap.trim().is_empty() {
                body.push_str(gap);
            } else if !gap.is_empty() {
                body.push(' ');
            }
        }
        let piece = &text[item.start..item.end.min(end)];
        if item.class == Class::Comment {
            body.push_str(piece.trim_end());
        } else {
            body.push_str(piece);
        }
    }
    let last = on_line.last().map_or(end, |item| item.end.min(end));
    let tail = &text[last..end];
    if !tail.trim().is_empty() {
        body.push_str(tail.trim_end());
    }
    body
}

/// What formatting must keep: each token's kind, and whether it
/// touches the token before it on its line. Newlines at the end of the
/// file are not kept: they end nothing.
fn shape(lexed: &Lexed) -> Vec<(Kind, bool)> {
    let mut previous: Option<usize> = None;
    let mut shape: Vec<(Kind, bool)> = lexed
        .tokens
        .iter()
        .filter(|token| token.kind != Kind::Eof)
        .map(|token| {
            if token.kind == Kind::Newline {
                return (Kind::Newline, false);
            }
            let touches = previous == Some(token.span.start);
            previous = Some(token.span.end);
            (token.kind.clone(), touches)
        })
        .collect();
    while shape.last().is_some_and(|(kind, _)| *kind == Kind::Newline) {
        shape.pop();
    }
    shape
}

#[cfg(test)]
mod tests;
