//! Shared filesystem policy for CLI and editor formatting.
#![deny(clippy::wildcard_enum_match_arm)]

use std::{
    fs,
    path::{Path, PathBuf},
};

use fipe_base::error::{cli, Entry};
use fipe_format::format::Options;
use yaml_rust2::{Yaml, YamlLoader};

/// Commented selected defaults used by `fipe fmt --generate-config`.
pub const TEMPLATE: &str = include_str!("format.yaml");

/// Read the nearest `fipefmt.yaml` above an input path. Ancestors are not merged.
///
/// ```
/// use fipe_host::format::options;
/// use std::path::Path;
/// let settings = options(Path::new("example.fipe")).unwrap();
/// assert!((1..=4096).contains(&settings.width));
/// ```
///
/// # Errors
/// A present configuration cannot be read, parsed or validated.
pub fn options(path: &Path) -> Result<Options, String> {
    options_with_entry(path).map_err(|(_, location, reason)| match location {
        Some(name) => format!("{}: {reason}", name.display()),
        None => reason,
    })
}

/// Read settings as in [`options`], keeping the entry and the original path.
///
/// ```
/// use fipe_host::format::{options, options_with_entry};
/// use std::path::Path;
/// let path = Path::new("example.fipe");
/// assert_eq!(options_with_entry(path).unwrap(), options(path).unwrap());
/// ```
///
/// # Errors
/// A directory or settings file cannot be read, or the settings are
/// invalid. The path is absent if the absolute input path was unavailable.
pub fn options_with_entry(
    path: &Path,
) -> Result<Options, (&'static Entry, Option<PathBuf>, String)> {
    let absolute = std::path::absolute(path)
        .map_err(|error| (&cli::FORMAT_DIRECTORY, None, error.to_string()))?;
    let Some(parent) = absolute.parent() else {
        return Ok(Options::default());
    };
    let parent = match fs::canonicalize(parent) {
        Ok(parent) => parent,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut normalized = std::path::PathBuf::new();
            for component in parent.components() {
                if component == std::path::Component::ParentDir {
                    normalized.pop();
                } else {
                    normalized.push(component);
                }
            }
            normalized
        }
        Err(error) => {
            return Err((
                &cli::FORMAT_DIRECTORY,
                Some(parent.to_path_buf()),
                error.to_string(),
            ));
        }
    };
    let mut options = Options::default();
    for directory in parent.ancestors() {
        let config = directory.join("fipefmt.yaml");
        let text = match fs::read_to_string(&config) {
            Ok(text) => text,
            Err(error) => {
                // A dangling configuration is present, not an absent ancestor.
                if error.kind() == std::io::ErrorKind::NotFound
                    && fs::symlink_metadata(&config).is_err_and(|missing| {
                        missing.kind() == std::io::ErrorKind::NotFound
                    })
                {
                    continue;
                }
                return Err((
                    &cli::FORMAT_READ_CONFIG,
                    Some(config),
                    error.to_string(),
                ));
            }
        };
        configure(&text, &mut options)
            .map_err(|(entry, reason)| (entry, Some(config), reason))?;
        break;
    }
    Ok(options)
}

fn configure(
    text: &str,
    options: &mut Options,
) -> Result<(), (&'static Entry, String)> {
    let documents = YamlLoader::load_from_str(text)
        .map_err(|error| (&cli::FORMAT_YAML, error.to_string()))?;
    let [Yaml::Hash(mapping)] = documents.as_slice() else {
        return Err((
            &cli::FORMAT_MAPPING,
            "expected one YAML mapping of formatter settings".into(),
        ));
    };
    for (key, value) in mapping {
        let Yaml::String(key) = key else {
            return Err((
                &cli::FORMAT_KEY,
                "formatter setting names must be strings".into(),
            ));
        };
        let value = match (key.as_str(), value) {
            ("width", Yaml::Integer(width)) => width.to_string(),
            ("width", _) => {
                return Err((
                    &cli::FORMAT_WIDTH,
                    "format width must be an integer between 1 and 4096".into(),
                ))
            }
            (_, Yaml::String(value)) => value.clone(),
            _ => {
                return Err((
                    &cli::FORMAT_STYLE_TYPE,
                    "formatter styles must be strings".into(),
                ))
            }
        };
        options
            .set_with_entry(key, &value)
            .map_err(|(entry, error)| (entry, format!("{key}: {error}")))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
