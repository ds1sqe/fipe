//! Colon commands and their arguments.

#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    describe::{names, types},
    host::HOST,
    ir, mir, render, rep, Mode, Outs, Repl,
};
use alloc::{format, string::String, vec::Vec};
use fipe_base::token::Source;
use fipe_semantic::{decl, resolve::Origin, typed};

/// The commands: how each is written, and what it does.
pub const COMMANDS: [(&str, &str); 11] = [
    (":ast", "the syntax tree of the last line that parsed"),
    (
        ":r [line]",
        "what each name of the line, or the last one, refers to",
    ),
    (
        ":t [line]",
        "the types of the line, or of the last accepted one",
    ),
    (
        ":ir [line]",
        "the checked unit of the line, or of the last one",
    ),
    (
        ":mir [line]",
        "the machine program of the line, or of the last one",
    ),
    (":load <stem or path>", "use the module of a file"),
    (
        ":checks [name]",
        "the session's checks, or those of a binding",
    ),
    (
        ":undo [n]",
        "take back the last n accepted lines, or the last one",
    ),
    (
        ":host [dir]",
        "load host declarations, tests/fixtures/host if none",
    ),
    (":help [name]", "this list, or a name's doc and type"),
    (":q", "quit"),
];

impl<H> Repl<H> {
    pub(super) fn command(&mut self, line: &str, out: &mut Outs) {
        let Some(command) = line.trim().strip_prefix(':') else {
            if !line.trim().is_empty() {
                self.start(line, Mode::Accept, out);
            }
            return;
        };
        let (name, arg) = command
            .split_once(char::is_whitespace)
            .map_or((command, ""), |(name, arg)| (name, arg.trim()));
        match (name, arg) {
            ("q", "") => {
                self.clear_input();
                self.closing = true;
            }
            ("t", "") => match &self.last {
                Some((report, text)) => types(&self.session, report, text, out),
                None => out.error(&rep::NO_ACCEPTED_LINE, "no accepted line"),
            },
            ("t", arg) => self.start(arg, Mode::Types, out),
            ("ir", "") => match &self.last {
                Some(_) => ir::render(self.display(None).as_ref(), out),
                None => out.error(&rep::NO_ACCEPTED_LINE, "no accepted line"),
            },
            ("ir", arg) => self.start(arg, Mode::Ir, out),
            ("mir", "") => match &self.last {
                Some(_) => mir::render(self.display(None).as_ref(), out),
                None => out.error(&rep::NO_ACCEPTED_LINE, "no accepted line"),
            },
            ("mir", arg) => self.start(arg, Mode::Mir, out),
            ("checks", arg) => {
                if !arg.is_empty() {
                    self.start(arg, Mode::Types, out);
                }
                self.checks((!arg.is_empty()).then_some(arg), out);
            }
            ("ast", "") => self.ast(out),
            ("ast" | "q", arg) => out.error(
                &rep::EXTRA_ARGUMENT,
                &format!(":{name} takes no argument, got `{arg}`"),
            ),
            ("r", "") => match &self.last {
                Some((report, text)) => names(&self.session, report, text, out),
                None => out.error(&rep::NO_ACCEPTED_LINE, "no accepted line"),
            },
            ("r", line) => self.start(line, Mode::Resolve, out),
            ("load", "") => out.error(
                &rep::LOAD_PATH,
                "missing file name. Use :load <stem or path>",
            ),
            ("load", arg) => self.load(arg, out),
            ("undo", arg) => self.undo(arg, out),
            ("host", dir) => self.request_host(dir, out),
            ("help", arg) => self.help(arg, out),
            _ => out.error(
                &rep::UNKNOWN_COMMAND,
                &format!("unknown command :{command}"),
            ),
        }
    }

    /// `:help`: the commands, one line each; `:help :cmd` that command's
    /// line; `:help name` the name's doc and type.
    fn help(&mut self, arg: &str, out: &mut Outs) {
        let width = COMMANDS.iter().map(|(usage, _)| usage.len()).max();
        let line = |(usage, what): &(&str, &str)| {
            let padding = " ".repeat(width.unwrap_or_default() - usage.len());
            format!("{usage}{padding}  {what}\n")
        };
        if arg.is_empty() {
            for command in &COMMANDS {
                out.write(line(command).as_bytes());
            }
        } else if let Some(name) = arg.strip_prefix(':').filter(|name| {
            !name.is_empty() && !name.contains(char::is_whitespace)
        }) {
            let found = COMMANDS
                .iter()
                .find(|(usage, _)| usage[1..].split(' ').next() == Some(name));
            match found {
                Some(command) => out.write(line(command).as_bytes()),
                None => out.error(
                    &rep::UNKNOWN_COMMAND,
                    &format!("unknown command :{name}"),
                ),
            }
        } else if is_name(arg) {
            self.start(arg, Mode::Help, out);
        } else {
            out.error(
                &rep::HELP_ARGUMENT,
                &format!(":help expects a name or :command, got `{arg}`"),
            );
        }
    }

    fn checks(&self, name: Option<&str>, out: &mut Outs) {
        for settled in self.session.settled(name) {
            if name.is_none() {
                if let Some(owner) = &settled.check.owner {
                    out.write(format!("{owner}: ").as_bytes());
                }
            }
            let test = self.check_test(&settled.check);
            out.write(render::settled(&settled, test).as_bytes());
        }
        let checks = self.session.checks(name);
        let lines: Vec<_> = checks
            .iter()
            .map(|check| render::check(check, None, self.check_test(check)))
            .collect();
        let mut counts = alloc::collections::BTreeMap::new();
        for line in &lines {
            *counts.entry(line).or_insert(0) += 1;
        }
        let mut offset = 0;
        let sources: alloc::collections::BTreeMap<_, _> = self
            .session
            .lines()
            .map(|text| {
                let start = offset;
                offset += text.len() + 2;
                (start, text)
            })
            .collect();
        for (check, line) in checks.iter().zip(&lines) {
            if name.is_none() {
                if let Some(owner) = &check.owner {
                    out.write(format!("{owner}: ").as_bytes());
                }
            }
            if counts.get(line).is_some_and(|count| *count > 1) {
                let (source, prefix, offset) = match &check.place_origin {
                    Origin::File(stem) => (
                        self.shown(stem).unwrap_or_default(),
                        format!("{stem}:"),
                        0,
                    ),
                    Origin::This
                    | Origin::Prelude
                    | Origin::Commands
                    | Origin::Host(_)
                    | Origin::Line(_) => sources
                        .range(..=check.place.start)
                        .next_back()
                        .map_or_else(
                            || (self.session.source(), String::new(), 0),
                            |(offset, text)| (*text, String::new(), *offset),
                        ),
                };
                let (line, column) =
                    Source::new(source).line_col(check.place.start - offset);
                out.write(
                    render::check(
                        check,
                        Some(&format!("{prefix}{line}:{column}")),
                        self.check_test(check),
                    )
                    .as_bytes(),
                );
            } else {
                out.write(line.as_bytes());
            }
        }
    }

    fn check_test(&self, check: &typed::Check) -> Option<&str> {
        if check.test_count <= 1 {
            return None;
        }
        let source = match &check.limit_origin {
            Origin::This | Origin::Line(_) => self.session.source(),
            Origin::File(stem) => self.shown(stem)?,
            Origin::Prelude => decl::prelude_source(),
            Origin::Commands => self
                .host_texts
                .iter()
                .find(|(name, _)| name == "commands")?
                .1
                .as_str(),
            Origin::Host(name) => {
                self.host_texts.iter().find(|(n, _)| n == name)?.1.as_str()
            }
        };
        Source::new(source).slice(check.limit)
    }

    /// `use` the module of a stem or path; a file name that is not a
    /// Name, such as `01-files`, is used by its name part, `files`.
    fn load(&mut self, arg: &str, out: &mut Outs) {
        let stem = arg.strip_suffix(".fipe").unwrap_or(arg);
        let file = stem.rsplit('/').next().unwrap_or(stem);
        let name = module_name(file);
        if name.is_empty() {
            let text = format!(
                "{}: {}: no module name in the file name\n",
                decl::visible(arg),
                rep::MODULE_NAME.label()
            );
            return out.write(text.as_bytes());
        }
        // The host's modules shadow file modules once `:host` runs.
        if HOST[1..].contains(&name.as_str()) {
            let text = format!(
                "{}: {}: `{name}` is reserved for a host module\n",
                decl::visible(arg),
                rep::HOST_MODULE.label()
            );
            return out.write(text.as_bytes());
        }
        let path = format!("{stem}.fipe");
        if self.cached(&name).is_some() && self.path(&name) != path {
            let text = format!("{file}: already loaded as `{name}`\n");
            return out.write(text.as_bytes());
        }
        self.before = (self.files.len(), self.paths.clone());
        if name != file {
            out.write(format!("{file} as {name}\n").as_bytes());
        }
        self.paths.retain(|(known, _)| *known != name);
        self.paths.push((name.clone(), path));
        self.start(&format!("use {name}"), Mode::Load, out);
    }
}

/// A qualified name: Name segments joined by dots.
fn is_name(text: &str) -> bool {
    text.split('.').all(|segment| {
        segment.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The Name part of a file stem: from its first letter or `_`, with
/// every other character that a Name cannot hold as `_`.
fn module_name(file: &str) -> String {
    file.trim_start_matches(|ch: char| !ch.is_ascii_alphabetic() && ch != '_')
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}
