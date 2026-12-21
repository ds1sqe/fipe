#![deny(clippy::wildcard_enum_match_arm)]

use super::{output::stdout, usage, Ran, USAGE};
use fipe_base::error::{self, cli};
use std::ffi::OsString;

pub fn run(args: &[OsString]) -> Ran {
    match args {
        [topic] if topic == "error" => list_families(),
        [topic, key] if topic == "error" => {
            let Some(entry) = key.to_str().and_then(error::find) else {
                let mut shown = String::new();
                for chunk in key.as_encoded_bytes().utf8_chunks() {
                    shown.extend(chunk.valid().escape_debug());
                    shown
                        .extend(chunk.invalid().escape_ascii().map(char::from));
                }
                return Err(usage(format!(
                    "{}: unknown error key '{shown}'\n\
                     Run 'fipe help error' to list the families.",
                    cli::ERROR_KEY.label()
                )));
            };
            stdout(format_args!("{}\n", entry.label()));
            stdout(format_args!("Kind: {}\n", entry.kind));
            paragraph(entry.summary);
            stdout(format_args!("\nWhy\n"));
            paragraph(entry.why);
            stdout(format_args!("\nFix\n"));
            paragraph(entry.fix);
        }
        _ => stdout(format_args!("{USAGE}")),
    }
    Ok(0)
}

fn list_families() {
    let segment_of = |family: &[&error::Entry]| {
        family[0].code.split_once('.').expect("dotted code").0
    };
    let width = error::families()
        .iter()
        .map(|family| segment_of(family).len())
        .fold("Segment".len(), usize::max);
    stdout(format_args!("Prefix  {:<width$}  Entries\n", "Segment"));
    for family in error::families() {
        let prefix = &family[0].id[..3];
        let segment = segment_of(family);
        stdout(format_args!(
            "{prefix:<6}  {segment:<width$}  {:>7}\n",
            family.len()
        ));
    }
    stdout(format_args!(
        "Use 'fipe help error ID' or 'fipe help error CODE' for one entry.\n"
    ));
}

fn paragraph(text: &str) {
    let mut line = String::with_capacity(80);
    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > 80 {
            stdout(format_args!("{line}\n"));
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    stdout(format_args!("{line}\n"));
}
