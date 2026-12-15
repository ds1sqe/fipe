use super::{usage, Ran, USAGE};
use fipe_base::error;
use std::ffi::OsString;

pub fn run(args: &[OsString]) -> Ran {
    match args {
        [topic] if topic == "error" => list_families(),
        [topic, key] if topic == "error" => {
            let key = key.to_string_lossy();
            let Some(entry) = error::find(&key) else {
                return Err(usage(format!(
                    "unknown error key '{}'\nRun 'fipe help error' to list the families.",
                    key.escape_debug()
                )));
            };
            println!("{}", entry.label());
            println!("Kind: {}", entry.kind);
            paragraph(entry.summary);
            println!("\nWhy");
            paragraph(entry.why);
            println!("\nFix");
            paragraph(entry.fix);
        }
        _ => print!("{USAGE}"),
    }
    Ok(0)
}

fn list_families() {
    println!("Prefix  Segment  Entries");
    for family in error::families() {
        let first = family[0];
        let prefix = &first.id[..3];
        let (segment, _) = first.code.split_once('.').expect("dotted code");
        println!("{prefix:<6}  {segment:<7}  {:>7}", family.len());
    }
    println!(
        "Use 'fipe help error ID' or 'fipe help error CODE' for one entry."
    );
}

fn paragraph(text: &str) {
    let mut line = String::with_capacity(80);
    for word in text.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > 80 {
            println!("{line}");
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    println!("{line}");
}
