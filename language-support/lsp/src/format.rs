//! Shared syntax-based formatting; the compatibility import remains public.
#![deny(clippy::wildcard_enum_match_arm)]

use fipe_base::{
    error::{cli, Entry},
    token::Source,
};
pub use fipe_format::format::{format, format_with, Options};
use fipe_host::display_path;
use serde_json::Value;

use crate::labelled;

/// Validate explicit shared layout options from initializationOptions.formatting.
///
/// # Errors
/// Options must be an object with known styles and a numeric width in 1 through 4096.
pub fn options(
    value: Option<&serde_json::Value>,
) -> Result<Options, &'static str> {
    let mut options = Options::default();
    apply(&mut options, value)?;
    Ok(options)
}

/// Apply only explicitly provided editor settings over file settings.
///
/// ```
/// use fipe_lsp::format::{apply, Options};
/// use serde_json::json;
/// let mut options = Options::default();
/// apply(&mut options, Some(&json!({"width": 80}))).unwrap();
/// assert_eq!(options.width, 80);
/// let result = apply(&mut options, Some(&json!({"width": "80"})));
/// assert_eq!(result, Err("format width must be numeric"));
/// ```
///
/// # Errors
/// Invalid setting names, styles or width.
pub fn apply(
    options: &mut Options,
    value: Option<&serde_json::Value>,
) -> Result<(), &'static str> {
    apply_settings(options, value).map_err(|(_, reason, _)| reason)
}

pub(crate) fn apply_for_request(
    options: &mut Options,
    value: Option<&Value>,
) -> Result<(), String> {
    apply_settings(options, value)
        .map_err(|(entry, _, detail)| labelled(entry, detail))
}

fn apply_settings(
    options: &mut Options,
    value: Option<&Value>,
) -> Result<(), (&'static Entry, &'static str, String)> {
    let Some(value) = value else {
        return Ok(());
    };
    let object = value.as_object().ok_or_else(|| {
        let reason = "formatting must be an object";
        (&cli::LSP_FORMATTING, reason, reason.to_owned())
    })?;
    for (key, value) in object {
        let problem = |(entry, reason)| {
            (entry, reason, format!("{key}={value}: {reason}"))
        };
        if key == "width" {
            if !value.is_number() {
                return Err(problem((
                    &cli::LSP_WIDTH_TYPE,
                    "format width must be numeric",
                )));
            }
            options
                .set_with_entry(key, &value.to_string())
                .map_err(problem)?;
        } else {
            let name = value.as_str().ok_or_else(|| {
                problem((
                    &cli::LSP_STYLE_TYPE,
                    "formatting styles must be strings; width must be numeric",
                ))
            })?;
            options.set_with_entry(key, name).map_err(problem)?;
        }
    }
    Ok(())
}

/// The open script supplies both the text to lay out and the source
/// positions in the command's one-based line and column notation.
pub(crate) fn script(
    text: &str,
    document: &lsp_types::Uri,
    settings: Option<&Value>,
) -> Result<String, String> {
    let path = crate::uri::path(document);
    let mut options = match &path {
        Some(path) => fipe_host::format::options_with_entry(path).map_err(
            |(entry, place, reason)| {
                let message = labelled(entry, reason);
                if let Some(place) = place {
                    format!("{}: {message}", display_path(&place))
                } else {
                    message
                }
            },
        )?,
        None => Options::default(),
    };
    apply_for_request(&mut options, settings)?;
    fipe_format::format::format_with_diagnostics(text, options, false).map_err(
        |errors| {
            let name = path.as_deref().map_or_else(
                || fipe_semantic::decl::visible(document.as_str()),
                display_path,
            );
            let source = Source::new(text);
            errors
                .into_iter()
                .map(|(entry, span, detail)| {
                    let site = span.map_or_else(String::new, |span| {
                        let (line, column) = source.line_col(span.start);
                        format!(":{line}:{column}")
                    });
                    format!("{name}{site}: {}", labelled(entry, detail))
                })
                .collect::<Vec<_>>()
                .join("; ")
        },
    )
}
