//! Loading host declarations and replaying accepted lines after replacement.

#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    checked,
    diagnostics::located,
    host_path,
    protocol::{DriveError, Out, RequestId},
    Outs, Parts, Repl, Reset, Wait,
};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};
use fipe_admit::admit::{CheckedReport, PrepareError};
use fipe_base::error::{hst, rep};
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_semantic::decl::{self, Declarations};

const HOST_DIR: &str = "tests/fixtures/host";
/// The command namespace first, then the host modules by name.
pub const HOST: [&str; 6] = ["commands", "fs", "sys", "cli", "text", "config"];

pub struct Replacement<H> {
    parts: Parts<H>,
    declarations: Declarations,
    texts: Vec<(String, String)>,
    dir: String,
    lines: Vec<String>,
}
pub struct Replay {
    pub(super) lines: Vec<String>,
    pub(super) next: usize,
}

impl<H> Repl<H> {
    /// Load host declarations by namespace, with `commands` first when
    /// present. Dotted module names create submodules. `dir` names where
    /// the sources come from, as a Fault in one is located.
    ///
    /// The name `main` is reserved for the entry. A refusal leaves the current
    /// host in place.
    ///
    /// ```
    /// use fipe_repl_core::{Out, Repl};
    /// let mut repl = Repl::new();
    /// let reply = repl.host_sources("host", &[("main", "pub n = 7")]).unwrap();
    /// let Out::Write(text) = &reply[0] else { panic!() };
    /// assert!(text.starts_with(b"host: error[HST004] host.main: host file main.fipe conflicts with the program entry"));
    /// ```
    ///
    /// # Errors
    /// [`DriveError::Busy`] while a request, boundary or replay is pending;
    /// [`DriveError::Closed`] after Exit.
    pub fn host_sources(
        &mut self,
        dir: &str,
        sources: &[(&str, &str)],
    ) -> Result<Vec<Out>, DriveError> {
        if self.quit {
            return Err(DriveError::Closed);
        }
        if self.wait.is_some() || self.replay.is_some() {
            return Err(DriveError::Busy);
        }
        let mut out = Outs::default();
        self.host(dir, sources, &mut out);
        self.run(&mut out);
        Ok(self.finish(out))
    }

    /// Load host declarations from a directory without interpreting it as input.
    ///
    /// # Errors
    /// [`DriveError::Busy`] while a request, boundary or replay is pending;
    /// [`DriveError::Closed`] after Exit.
    pub fn host_directory(
        &mut self,
        dir: &str,
    ) -> Result<Vec<Out>, DriveError> {
        if self.quit {
            return Err(DriveError::Closed);
        }
        if self.wait.is_some() || self.replay.is_some() {
            return Err(DriveError::Busy);
        }
        let mut out = Outs::default();
        self.request_host(dir, &mut out);
        Ok(self.finish(out))
    }

    pub(super) fn request_host(&mut self, dir: &str, out: &mut Outs) {
        let dir = if dir.is_empty() { HOST_DIR } else { dir };
        if dir.contains('\0') {
            out.error(
                &rep::HOST_NUL,
                &format!("host path contains a NUL character in `{dir}`"),
            );
            return;
        }
        let id = RequestId::new();
        out.0.push(Out::File {
            id: id.clone(),
            path: host_path(dir, HOST[0]),
        });
        self.wait = Some(Wait::Host {
            id,
            dir: dir.to_string(),
            texts: Vec::new(),
        });
    }

    /// Rebuild the session over the host's declarations and replay the
    /// accepted lines, answering their `use` requests from the cache.
    pub(super) fn host(
        &mut self,
        dir: &str,
        texts: &[(&str, &str)],
        out: &mut Outs,
    ) {
        if texts.iter().any(|(name, _)| *name == "main") {
            return out.write(
                format!(
                    "{}: {}: host file main.fipe conflicts with the program entry\n",
                    decl::visible(dir),
                    hst::HOST_MAIN.label()
                ).as_bytes()
            );
        }
        let mut declarations = Declarations::new();
        let mut failed = false;
        for (name, text) in texts {
            let result = if *name == "commands" {
                declarations.commands(text)
            } else {
                declarations.module(name, text)
            };
            if let Err(errors) = result {
                failed = true;
                let path = format!("{}:", decl::visible(&host_path(dir, name)));
                for error in errors {
                    let (site, message) = error.diagnostic(text);
                    if let Some(span) = site {
                        located(&path, text, span, &message, out);
                    } else {
                        out.write(format!("{path} {message}\n").as_bytes());
                    }
                }
            }
        }
        if failed {
            return;
        }
        let checked = checked(
            &declarations,
            None,
            self.strict,
            self.compile_budget,
            self.hosted,
            self.machine.budget(),
        );
        let parts = match checked {
            Ok(parts) => parts,
            Err(reason) => {
                return out.write(
                    format!("{}: {reason}\n", decl::visible(dir)).as_bytes(),
                );
            }
        };
        let replacement = Replacement {
            parts,
            declarations,
            texts: texts
                .iter()
                .map(|(name, text)| (String::from(*name), String::from(*text)))
                .collect(),
            dir: String::from(dir),
            lines: self.session.lines().map(String::from).collect(),
        };
        self.reset(Reset::Host(Box::new(replacement)), out);
    }

    /// A new producer and machine over the replacement's declarations;
    /// the old ones are dropped here, once the driver disposed what it
    /// owned of them.
    pub(super) fn install(&mut self, replacement: Replacement<H>) {
        self.host_texts = replacement.texts;
        self.host_dir = replacement.dir;
        self.declarations = replacement.declarations;
        // A full replacement: the library goes with the declarations.
        self.prepared = None;
        self.session = replacement.parts.session;
        self.machine = replacement.parts.machine;
        self.offers = replacement.parts.offers;
        self.refusing = replacement.parts.refusing;
        self.last = None;
        self.parsed = None;
        self.replay = Some(Replay {
            lines: replacement.lines,
            next: 0,
        });
    }

    /// Accept a line again, answering its `use` requests from the cache.
    pub(super) fn replay(
        &mut self,
        line: &str,
    ) -> Result<CheckedReport, PrepareError> {
        self.before = (self.files.len(), self.paths.clone());
        let mut outcome = self.session.line(line);
        loop {
            match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let text = self.cached(&stem).map(String::from);
                    outcome = self.session.reply(Reply::File(text))?;
                }
                Outcome::Request(Request::Call { .. }) => {
                    unreachable!("a session asks only for files")
                }
                Outcome::Done(report) => return report,
            }
        }
    }
}
