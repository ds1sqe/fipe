//! Shared filesystem policy for CLI and editor formatting.
use std::{fs, path::Path};

use fipe::format::Options;
use yaml_rust2::{Yaml, YamlLoader};

/// Commented selected defaults used by `fipe fmt --generate-config`.
pub const TEMPLATE: &str = include_str!("format.yaml");

/// Read the nearest `fipefmt.yaml` above an input path. Ancestors are not merged.
///
/// # Errors
/// A present configuration cannot be read, parsed or validated.
pub fn options(path: &Path) -> Result<Options, String> {
    let absolute =
        std::path::absolute(path).map_err(|error| error.to_string())?;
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
        Err(error) => return Err(format!("{}: {error}", parent.display())),
    };
    let mut options = Options::default();
    for directory in parent.ancestors() {
        let config = directory.join("fipefmt.yaml");
        let text = match fs::read_to_string(&config) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A dangling configuration is present, not an absent ancestor.
                match fs::symlink_metadata(&config) {
                    Err(missing)
                        if missing.kind() == std::io::ErrorKind::NotFound =>
                    {
                        continue
                    }
                    _ => return Err(format!("{}: {error}", config.display())),
                }
            }
            Err(error) => return Err(format!("{}: {error}", config.display())),
        };
        configure(&text, &mut options)
            .map_err(|error| format!("{}: {error}", config.display()))?;
        break;
    }
    Ok(options)
}

fn configure(text: &str, options: &mut Options) -> Result<(), String> {
    let documents =
        YamlLoader::load_from_str(text).map_err(|error| error.to_string())?;
    let [Yaml::Hash(mapping)] = documents.as_slice() else {
        return Err("expected one YAML mapping of formatter settings".into());
    };
    for (key, value) in mapping {
        let Yaml::String(key) = key else {
            return Err("formatter setting names must be strings".into());
        };
        let value = match (key.as_str(), value) {
            ("width", Yaml::Integer(width)) => width.to_string(),
            ("width", _) => {
                return Err(
                    "format width must be an integer between 1 and 4096".into(),
                )
            }
            (_, Yaml::String(value)) => value.clone(),
            _ => return Err("formatter styles must be strings".into()),
        };
        options
            .set(key, &value)
            .map_err(|error| format!("{key}: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_uses_shared_styles_and_rejects_invalid_documents() {
        let mut options = Options::default();
        configure(
            "width: 72\ndocs: entries\nsignature: aligned\n",
            &mut options,
        )
        .unwrap();
        assert_eq!(options.width, 72);
        assert_eq!(
            options.docs,
            Some(fipe::documentation::ParameterStyle::Entries)
        );
        for text in [
            "width: 0",
            "width: -1",
            "width: '80'",
            "width: 1.5",
            "width: 2\nwidth: 3",
            "unknown: x",
            "body: unknown",
            "[width, 80]",
            "---\n{}\n---\n{}",
            "docs: [entries]",
            "width: [",
        ] {
            assert!(
                configure(text, &mut Options::default()).is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn nearest_configuration_replaces_ancestors_and_is_read_fresh() {
        let root = std::env::temp_dir().join(alloc_name());
        let child = root.join("child");
        fs::create_dir_all(&child).unwrap();
        fs::write(root.join("fipefmt.yaml"), "width: 72\nbody: compact\n")
            .unwrap();
        assert_eq!(options(&child.join("input.fipe")).unwrap().width, 72);
        fs::write(child.join("fipefmt.yaml"), "fields: preserve\n").unwrap();
        let selected = options(&child.join("input.fipe")).unwrap();
        assert_eq!(selected.width, Options::default().width);
        assert_eq!(selected.body, Options::default().body);
        fs::write(child.join("fipefmt.yaml"), "width: 0\n").unwrap();
        assert!(options(&child.join("input.fipe")).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    fn alloc_name() -> String {
        format!(
            "fipe-format-config-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )
    }
}
