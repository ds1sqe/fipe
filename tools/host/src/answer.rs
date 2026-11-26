//! A host call's answer: each declaration of `decl/` performed on the
//! real machine, its reply of the declared shape.
use crate::{environment, Host};
use fipe::{
    admission::{
        Entry, Interface, Invocation, Profile, ProfileLimits, RunError,
        Transport,
    },
    embed::{Reply, Request},
    ir::{self, Tables},
    resolve::Origin,
    token::Span,
    value::{Prelude, Record, Value},
};
use fipe_host_runtime::work::Site;
use std::{
    fs::{self, Metadata, OpenOptions},
    io::Write as _,
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

/// One std member's implementation: the `namespace.label` it answers,
/// its transport on the checked path and its body. The legacy
/// [`Host::answer`] and the checked [`Host::profile`] both dispatch
/// through this table, so each member has one body.
struct Member {
    key: &'static str,
    transport: Transport,
    body: fn(&mut Host, &Call<'_>) -> Result<Value, String>,
}

/// Every member the std host implements, by `namespace.label`. A
/// member whose parameters and result are all `()`, `Bool`, `Integer`
/// (`U64` lowers to it) or `String` is `Scalar`; any other carries a
/// `Value` (entries, resources, sinks, sequences, `Maybe`, `Result`).
const MEMBERS: &[Member] = &[
    // A source or a sink is its path as written; an entry is the file
    // system's; a missing one Faults, as the conformance host's does.
    // One body serves the three `read`s (`Src`, `Sink`, `Entry`).
    member("commands.read", Transport::Data, |_, call| {
        let prelude = call.prelude();
        let declared = &call.tables.declarations[call.declaration];
        Ok(match read_target(call.tables, &declared.ty) {
            Some("Entry") => prelude.ok(call
                .entries()
                .at(&call.base, &call.text(0))?
                .ok_or_else(|| format!("no entry {}", call.text(0)))?),
            _ => prelude.ok(Value::text(&call.text(0))),
        })
    }),
    member("commands.ls", Transport::Data, |_, call| {
        call.entries().list(
            &call.base,
            &call.text(0),
            call.flag(2).then(|| call.number(3)),
            &call.text(4),
        )
    }),
    member("fs.list", Transport::Data, |_, call| {
        let written = Path::new(&call.text(0)).join(call.text(1));
        let written = written.to_string_lossy();
        call.entries().list(&call.base, &written, None, "*")
    }),
    member("commands.find", Transport::Data, |_, call| {
        let prelude = call.prelude();
        Ok(call
            .entries()
            .at(&call.base, &call.text(0))?
            .map_or_else(|| prelude.nothing(), |entry| prelude.just(entry)))
    }),
    member("commands.cat", Transport::Data, |_, call| {
        let path = call.base.join(call.text(0));
        let bytes = fs::read(&path).map_err(|error| {
            format!("cannot read {}: {error}", call.text(0))
        })?;
        let body = String::from_utf8(bytes)
            .map_err(|_| format!("{} is not UTF-8 text", call.text(0)))?;
        Ok(Value::text(&body))
    }),
    member("commands.grep", Transport::Scalar, |_, call| {
        let pattern = call.text(0);
        let lines: String = call
            .text(1)
            .lines()
            .filter(|line| line.contains(pattern.as_str()))
            .flat_map(|line| [line, "\n"])
            .collect();
        Ok(Value::text(&lines))
    }),
    member("commands.rm", Transport::Data, |host, call| {
        Ok(host.remove(call, &call.text(0)))
    }),
    member("fs.remove", Transport::Data, |host, call| {
        let written = Path::new(&call.text(0)).join(call.text(1));
        Ok(host.remove(call, &written.to_string_lossy()))
    }),
    member("commands.put", Transport::Data, |host, call| {
        host.write(call, true)
    }),
    member("commands.append", Transport::Data, |host, call| {
        host.write(call, false)
    }),
    member("commands.root", Transport::Data, |_, _| {
        Ok(Value::text("/"))
    }),
    member("commands.out", Transport::Data, |_, _| {
        Ok(Value::text("out"))
    }),
    member("commands.Rd", Transport::Data, |host, call| {
        host.resource(call.number(0))
    }),
    member("sys.lookup", Transport::Data, |host, call| {
        host.lookup(&call.base.join(call.text(0)).join(call.text(1)))
    }),
    member("fs.size", Transport::Data, |_, call| {
        Ok(match call.arguments.first() {
            Some(Value::Record(record)) => record.fields[2].clone(),
            _ => Value::Int(0),
        })
    }),
    member("cli.args", Transport::Data, |host, _| {
        Ok(Value::seq(
            host.args.iter().map(|arg| Value::text(arg)).collect(),
        ))
    }),
    member("cli.env", Transport::Data, |_, call| {
        let prelude = call.prelude();
        Ok(std::env::var(call.text(0)).map_or_else(
            |_| prelude.nothing(),
            |value| prelude.just(Value::text(&value)),
        ))
    }),
    member("text.trim", Transport::Scalar, |_, call| {
        Ok(Value::text(call.text(0).trim()))
    }),
    member("text.wrap", Transport::Scalar, |_, call| {
        Ok(Value::text(&wrap(&call.text(1), call.number(0))))
    }),
    // Ungranted calls answer `Err Denied` without sampling a clock.
    member(
        "time_effects.monotonic_now",
        Transport::Value,
        |host, call| host.time.monotonic_now(call.tables),
    ),
    member("time_effects.wall_now", Transport::Value, |host, call| {
        host.time.wall_now(call.tables)
    }),
    member("time_effects.elapsed", Transport::Value, |host, call| {
        host.time.elapsed(call.tables, call.arguments)
    }),
    member("time_effects.sleep", Transport::Value, |host, call| {
        // The std host keeps no source text: span and namespace locate it.
        let site = Site {
            source: Rc::from(""),
            namespace: call.site.1,
            span: call.site.0,
        };
        host.time.sleep(call.tables, call.arguments, site)
    }),
];

const fn member(
    key: &'static str,
    transport: Transport,
    body: fn(&mut Host, &Call<'_>) -> Result<Value, String>,
) -> Member {
    Member {
        key,
        transport,
        body,
    }
}

/// The member answering `key`, a `namespace.label`.
fn find(key: &str) -> Option<&'static Member> {
    MEMBERS.iter().find(|member| member.key == key)
}

/// An `environment` member's body: it reads only the supplied
/// environment, never the policy or the process.
type EnvBody =
    fn(&environment::Environment, &Invocation<'_>) -> Result<Value, String>;

/// The `environment` members, by `namespace.label`. Only
/// [`Host::profile`] binds them, each as `Value`: [`Host::answer`] and
/// [`Host::data_members`] read [`MEMBERS`] alone, so the legacy and
/// native routes still have no `environment` member.
const ENV_MEMBERS: &[(&str, EnvBody)] = &[
    ("environment.args", |environment, call| {
        environment.args(call.tables())
    }),
    ("environment.get", |environment, call| {
        environment.get(call.tables(), call.arguments())
    }),
    ("environment.vars", |environment, call| {
        environment.vars(call.tables())
    }),
    ("environment.cwd", |environment, call| {
        environment.cwd(call.tables())
    }),
];

/// A host call as the member bodies read it, from a legacy request or
/// a checked invocation alike.
struct Call<'a> {
    tables: &'a Tables,
    declaration: usize,
    arguments: &'a [Value],
    /// Where paths resolve: see [`Host::base`].
    base: PathBuf,
    /// The call's span and namespace; a legacy request carries none.
    site: (Span, usize),
}

impl Call<'_> {
    fn prelude(&self) -> Prelude {
        Prelude::new(self.tables)
    }

    const fn entries(&self) -> Entries<'_> {
        Entries {
            tables: self.tables,
        }
    }

    fn text(&self, at: usize) -> String {
        text(self.arguments.get(at))
    }

    fn flag(&self, at: usize) -> bool {
        let prelude = self.prelude();
        self.arguments
            .get(at)
            .is_some_and(|value| prelude.is_true(value))
    }

    fn number(&self, at: usize) -> usize {
        match self.arguments.get(at) {
            Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0),
            _ => 0,
        }
    }
}

impl Host {
    /// The data-capable selectors, taken from the actual Standard handler registry.
    #[must_use]
    pub fn data_members() -> &'static [&'static str] {
        static KEYS: std::sync::OnceLock<Vec<&'static str>> =
            std::sync::OnceLock::new();
        KEYS.get_or_init(|| {
            MEMBERS
                .iter()
                .filter(|handler| handler.transport != Transport::Value)
                .map(|handler| handler.key)
                .collect()
        })
    }

    /// The std host's checked handler table over `interface`: one
    /// entry for each provider member of a std namespace whose
    /// `namespace.label` this host implements, with that member's
    /// transport, dispatching to the same body as [`Host::answer`].
    ///
    /// It takes the interface by value because [`Profile::new`] owns
    /// it, and binds no host: the handlers capture only their table
    /// row, so the profile is `'static` and receives the `Host` at each
    /// dispatch. Pass [`crate::interface`] for the std declarations; an
    /// interface with further members gets no entry for them, so a run
    /// that reaches one is refused `MissingMember`. The `environment`
    /// members are bound here alone, answering from
    /// [`Host::with_environment`].
    ///
    /// # Errors
    /// The [`Profile::new`] refusals, which a std interface never meets.
    pub fn profile(
        interface: Interface,
    ) -> Result<Profile<'static, Self, Reply>, RunError> {
        let entries = interface
            .members()
            .iter()
            .enumerate()
            .filter_map(|(selector, source)| {
                let namespace = match &source.member.origin {
                    Origin::Host(name) => name.as_str(),
                    Origin::Commands => "commands",
                    _ => return None,
                };
                if !source.member.provider {
                    return None;
                }
                let key = format!("{namespace}.{}", source.member.name);
                if let Some(member) = find(&key) {
                    return Some(Entry::new(
                        interface.provider(selector)?,
                        member.transport,
                        move |host: &mut Self, invocation: Invocation<'_>| {
                            host.invoke(member, &invocation)
                        },
                    ));
                }
                let &(_, body) =
                    ENV_MEMBERS.iter().find(|(row, _)| *row == key)?;
                Some(Entry::new(
                    interface.provider(selector)?,
                    Transport::Value,
                    move |host: &mut Self, invocation: Invocation<'_>| {
                        host.failed_output().unwrap_or_else(|| {
                            Reply::Value(body(&host.environment, &invocation))
                        })
                    },
                ))
            })
            .collect();
        Profile::new(interface, entries, ProfileLimits::default())
    }

    /// Answer a checked call by its member's body. While the output
    /// streams are failed, the call gets that failure without its
    /// effect, as [`Host::run`] answers a call after a failed flush.
    fn invoke(
        &mut self,
        member: &Member,
        invocation: &Invocation<'_>,
    ) -> Reply {
        if let Some(failed) = self.failed_output() {
            return failed;
        }
        let mut call = self.call(
            invocation.tables(),
            invocation.declaration(),
            invocation.arguments(),
            invocation.environment(),
        );
        call.site = (invocation.site(), invocation.namespace());
        Reply::Value((member.body)(self, &call))
    }

    /// The reply of any call while the output streams are failed.
    fn failed_output(&self) -> Option<Reply> {
        self.output_error.as_deref().map(|(_, message)| {
            Reply::Value(Err(format!("cannot write output: {message}")))
        })
    }

    /// Answer a request: a host call performed, or a file module's
    /// source read from the working directory (`<stem>.fipe`).
    ///
    /// A call's failure the declared result cannot carry is
    /// `Reply::Value(Err(reason))`, which Faults `Host` at the call.
    pub fn answer(&mut self, request: &Request, tables: &Tables) -> Reply {
        match request {
            Request::File { stem } => Reply::File(
                fs::read_to_string(
                    self.policy.cwd().join(format!("{stem}.fipe")),
                )
                .ok(),
            ),
            Request::Call {
                declaration,
                arguments,
                environment,
            } => {
                let call =
                    self.call(tables, *declaration, arguments, environment);
                let declared = &tables.declarations[*declaration];
                let key = format!(
                    "{}.{}",
                    tables.namespaces[declared.namespace], declared.label
                );
                Reply::Value(find(&key).map_or_else(
                    || Err(format!("the std host has no {key}")),
                    |member| (member.body)(self, &call),
                ))
            }
        }
    }

    /// A call's view for the member bodies.
    fn call<'a>(
        &self,
        tables: &'a Tables,
        declaration: usize,
        arguments: &'a [Value],
        environment: &[(usize, Value)],
    ) -> Call<'a> {
        Call {
            tables,
            declaration,
            arguments,
            base: self.base(environment, tables),
            site: (Span::default(), 0),
        }
    }

    /// The directory paths resolve against: the innermost `with cwd`
    /// open at the call, or the working directory.
    fn base(&self, environment: &[(usize, Value)], tables: &Tables) -> PathBuf {
        environment
            .iter()
            .rev()
            .find_map(|(key, value)| match value {
                Value::Text(dir) if tables.keys[*key] == "cwd" => {
                    Some(self.policy.cwd().join(dir.as_str()))
                }
                _ => None,
            })
            .unwrap_or_else(|| self.policy.cwd().to_path_buf())
    }

    /// Remove a file, a link or an empty directory under the write
    /// roots: `Ok ()`, or `Err fs.Error` with the reason.
    fn remove(&self, call: &Call<'_>, written: &str) -> Value {
        let (tables, base, prelude) = (call.tables, &call.base, call.prelude());
        let removed =
            self.policy
                .writable(base, written, false)
                .and_then(|target| {
                    let meta =
                        fs::symlink_metadata(&target).map_err(|error| {
                            format!("cannot remove {written}: {error}")
                        })?;
                    let removed = if meta.is_dir() {
                        fs::remove_dir(&target)
                    } else {
                        fs::remove_file(&target)
                    };
                    removed.map_err(|error| {
                        format!("cannot remove {written}: {error}")
                    })
                });
        match removed {
            Ok(()) => prelude.ok(Value::Unit),
            Err(message) => {
                prelude.err(meaning(tables, "fs", "Error").map_or_else(
                    || Value::text(&message),
                    |meaning| {
                        Value::Record(Rc::new(Record {
                            meaning,
                            constructor: 0,
                            fields: vec![Value::text(&message)],
                        }))
                    },
                ))
            }
        }
    }

    /// The resource a `sys.lookup` numbered: its path.
    fn resource(&self, number: usize) -> Result<Value, String> {
        let path = self
            .resources
            .get(number)
            .ok_or_else(|| format!("no resource numbered {number}"))?;
        Ok(Value::text(&path.to_string_lossy()))
    }

    /// Number an existing path as a resource.
    fn lookup(&mut self, path: &Path) -> Result<Value, String> {
        let path = fs::canonicalize(path).map_err(|error| {
            format!("no resource {}: {error}", path.display())
        })?;
        self.resources.push(path);
        Ok(Value::Int(
            i64::try_from(self.resources.len() - 1).unwrap_or(i64::MAX),
        ))
    }

    /// Write a call's bytes to its sink: `out` is the success output,
    /// any other a file under the write roots, replaced or extended.
    fn write(
        &mut self,
        call: &Call<'_>,
        replace: bool,
    ) -> Result<Value, String> {
        let bytes = bytes(call.arguments.get(1))?;
        let sink = call.text(0);
        if sink == "out" {
            self.sink.success.extend(bytes);
            return Ok(Value::Unit);
        }
        let target = self.policy.writable(&call.base, &sink, true)?;
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(replace)
            .append(!replace)
            .open(&target)
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(|error| format!("cannot write {sink}: {error}"))?;
        Ok(Value::Unit)
    }
}

/// The text of a source, a sink, a resource or an entry's path.
fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Text(text)) => text.as_str().to_owned(),
        Some(Value::Record(record)) => match record.fields.get(1) {
            Some(Value::Text(path)) => path.as_str().to_owned(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The bytes of a `Vec<U8>` value.
fn bytes(value: Option<&Value>) -> Result<Vec<u8>, String> {
    let Some(Value::Seq(parts)) = value else {
        return Err(String::from("a write takes bytes"));
    };
    parts
        .iter()
        .map(|part| match part {
            Value::Int(byte) => u8::try_from(*byte).ok(),
            _ => None,
        })
        .collect::<Option<_>>()
        .ok_or_else(|| String::from("a write takes bytes"))
}

/// A meaning by its namespace and label.
pub fn meaning(tables: &Tables, namespace: &str, label: &str) -> Option<usize> {
    tables.meanings.iter().position(|meaning| {
        meaning.label == label
            && tables.namespaces[meaning.namespace] == namespace
    })
}

/// The fieldless constructor `label` of `namespace.ty`.
pub fn constructor(
    tables: &Tables,
    namespace: &str,
    ty: &str,
    label: &str,
) -> Option<Value> {
    let meaning = meaning(tables, namespace, ty)?;
    let constructor = tables.meanings[meaning]
        .constructors
        .iter()
        .position(|constructor| constructor.label == label)?;
    Some(Value::Record(Rc::new(Record {
        meaning,
        constructor,
        fields: Vec::new(),
    })))
}

/// The label of the `Ok` side of a `String -> Result<T, _>` reader.
fn read_target<'t>(tables: &'t Tables, ty: &ir::Type) -> Option<&'t str> {
    let ir::Type::Function { result, .. } = ty else {
        return None;
    };
    let ir::Type::Meaning { arguments, .. } = result.as_ref() else {
        return None;
    };
    let Some(ir::Type::Meaning { index, .. }) = arguments.first() else {
        return None;
    };
    Some(tables.meanings[*index].label.as_str())
}

/// Entries of the command namespace's `Entry` type.
struct Entries<'a> {
    tables: &'a Tables,
}

impl Entries<'_> {
    /// The entry at a path as written, when it exists.
    fn at(&self, base: &Path, written: &str) -> Result<Option<Value>, String> {
        fs::metadata(base.join(written))
            .ok()
            .map(|meta| self.entry(written, &meta))
            .transpose()
    }

    /// The entry at a path as written, with its metadata.
    fn entry(&self, written: &str, meta: &Metadata) -> Result<Value, String> {
        let meaning = meaning(self.tables, "commands", "Entry")
            .ok_or_else(|| String::from("the unit names no Entry"))?;
        let trimmed = written.trim_end_matches('/');
        let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
        let age = meta
            .modified()
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok())
            .map_or(0, |age| age.as_secs());
        let int = |n: u64| Value::Int(i64::try_from(n).unwrap_or(i64::MAX));
        Ok(Value::Record(Rc::new(Record {
            meaning,
            constructor: 0,
            fields: vec![
                Value::text(name),
                Value::text(written),
                int(meta.len()),
                int(age),
            ],
        })))
    }

    /// The entries of a directory as written, by path: a file lists
    /// itself; `depth`, when recursive, is how many levels to visit.
    fn list(
        &self,
        base: &Path,
        written: &str,
        depth: Option<usize>,
        pattern: &str,
    ) -> Result<Value, String> {
        let path = base.join(written);
        let meta = fs::metadata(&path)
            .map_err(|error| format!("cannot list {written}: {error}"))?;
        let mut found = Vec::new();
        if meta.is_dir() {
            self.visit(
                &path,
                written,
                depth.unwrap_or(1).max(1),
                pattern,
                &mut found,
            )?;
        } else {
            found.push((written.to_owned(), self.entry(written, &meta)?));
        }
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(Value::seq(
            found.into_iter().map(|(_, entry)| entry).collect(),
        ))
    }

    fn visit(
        &self,
        dir: &Path,
        written: &str,
        depth: usize,
        pattern: &str,
        found: &mut Vec<(String, Value)>,
    ) -> Result<(), String> {
        let listing = fs::read_dir(dir)
            .map_err(|error| format!("cannot list {written}: {error}"))?;
        for item in listing {
            let item = item
                .map_err(|error| format!("cannot list {written}: {error}"))?;
            let name = item.file_name().to_string_lossy().into_owned();
            let path = if written.ends_with('/') {
                format!("{written}{name}")
            } else {
                format!("{written}/{name}")
            };
            let full = item.path();
            let meta = fs::metadata(&full)
                .or_else(|_| fs::symlink_metadata(&full))
                .map_err(|error| format!("cannot list {path}: {error}"))?;
            if matches(pattern.as_bytes(), name.as_bytes()) {
                found.push((path.clone(), self.entry(&path, &meta)?));
            }
            // A link to a directory is listed, never entered.
            let real_dir = item.file_type().is_ok_and(|kind| kind.is_dir());
            if depth > 1 && real_dir {
                self.visit(&full, &path, depth - 1, pattern, found)?;
            }
        }
        Ok(())
    }
}

/// Whether a name matches a pattern of `*` (any run) and `?` (any one
/// byte).
fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            matches(&pattern[1..], name)
                || (!name.is_empty() && matches(pattern, &name[1..]))
        }
        (Some(b'?'), Some(_)) => matches(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) if p == n => matches(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// Each line of a text wrapped at word boundaries to `width`; a word
/// longer than the width stands on a line of its own.
fn wrap(text: &str, width: usize) -> String {
    text.split('\n')
        .map(|line| {
            let mut out = String::new();
            let mut column = 0;
            for word in line.split_whitespace() {
                let len = word.chars().count();
                if column > 0 && column + 1 + len > width {
                    out.push('\n');
                    column = 0;
                } else if column > 0 {
                    out.push(' ');
                    column += 1;
                }
                out.push_str(word);
                column += len;
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{find, matches, wrap, Origin, MEMBERS};

    /// Every provider member the std declarations name has a row, and
    /// every row serves a declared member: the profile binds them all.
    #[test]
    fn every_std_member_has_one_entry() {
        let interface = crate::interface();
        let mut keys = Vec::new();
        for source in interface.members() {
            let namespace = match &source.member.origin {
                Origin::Host(name) => name.clone(),
                Origin::Commands => String::from("commands"),
                _ => continue,
            };
            if !source.member.provider {
                continue;
            }
            let key = format!("{namespace}.{}", source.member.name);
            assert!(find(&key).is_some(), "no entry for {key}");
            keys.push(key);
        }
        // The three `read`s (`Src`, `Sink`, `Entry`) share one row.
        assert_eq!(keys.len(), 25, "{keys:?}");
        assert_eq!(
            keys.iter().filter(|key| *key == "commands.read").count(),
            3
        );
        for member in MEMBERS {
            assert!(
                keys.iter().any(|key| key == member.key),
                "{} is undeclared",
                member.key
            );
        }
        crate::Host::profile(interface).expect("the std profile binds");
    }

    #[test]
    fn a_pattern_matches_runs_and_single_bytes() {
        assert!(matches(b"*", b""));
        assert!(matches(b"*.conf", b"fipe.conf"));
        assert!(!matches(b"*.conf", b"fipe.confx"));
        assert!(matches(b"a?c", b"abc"));
        assert!(!matches(b"a?c", b"ac"));
    }

    #[test]
    fn wrapping_breaks_at_words_and_keeps_line_feeds() {
        assert_eq!(wrap("aa bb cc", 5), "aa bb\ncc");
        assert_eq!(wrap("a\nb c\n", 72), "a\nb c\n");
        assert_eq!(wrap("toolongword x", 4), "toolongword\nx");
    }
}
