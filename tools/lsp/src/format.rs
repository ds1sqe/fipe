//! Shared syntax-based formatting; the compatibility import remains public.
pub use fipe::format::{format, format_with, Options};

/// Validate explicit shared layout options from initializationOptions.formatting.
///
/// # Errors
/// Options must be an object with known styles and a positive numeric width.
pub fn options(
    value: Option<&serde_json::Value>,
) -> Result<Options, &'static str> {
    let mut options = Options::default();
    let Some(value) = value else {
        return Ok(options);
    };
    let object = value.as_object().ok_or("formatting must be an object")?;
    for (key, value) in object {
        if key == "width" {
            if !value.is_number() {
                return Err("format width must be numeric");
            }
            options.set(key, &value.to_string())?;
        } else {
            options.set(
                key,
                value.as_str().ok_or(
                    "formatting styles must be strings; width must be numeric",
                )?,
            )?;
        }
    }
    Ok(options)
}
