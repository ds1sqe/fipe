//! The compilation cache: frozen transfer graphs written as bytes, read
//! back over the nodes of earlier entries, and kept in a [`Store`] under
//! names derived from everything the cold check reads.
//!
//! An entry is the narrowed graph a transfer would freeze, plus a [`Side`]
//! record of what a cached report returns that the graph omits. An entry
//! encoded over a [`Base`] (the producer's, then the source context's)
//! refers to the base's nodes by ordinal. A script entry avoids copying
//! the Prelude and shares its producer and checked declarations on decode.
//! The stored form adds a header: kind, build id, key, and the digests of
//! the payload and of the base entries it was encoded over.
pub use super::transfer::source::Base;
use crate::codec::{sha256, DecodeError};

use super::{
    producer::{Code, Producer},
    transfer::source::{self, Graph, Product},
    Charges, Limits,
};
use crate::hir::Assessment;
use crate::infer::catalog::CheckedDeclarations;
use crate::meter::transfer::{TransferError, TransferLimits, TransferMeter};
use alloc::{format, rc::Rc, string::String, vec::Vec};
use core::cell::OnceCell;
use sha256::Sha256;

/// Opaque named bytes that a compilation cache keeps for one build.
///
/// The store is trusted like the binary that uses it: `get` must return
/// only bytes this build gave to `put` under the same name. Every entry
/// names its kind, build, key and payload checksum, so a stale, foreign,
/// swapped, torn or corrupt entry misses and the source is checked cold.
/// Anyone who can write the store can still forge an entry, exactly as
/// they could replace the binary. A hit is charged the totals its cold
/// check was charged, so it admits and refuses exactly as a miss does.
pub trait Store {
    /// The bytes last put under `name`, if any.
    fn get(&self, name: &str) -> Option<Vec<u8>>;
    /// Keep `bytes` under `name`. A name can come again: the new bytes
    /// replace the ones there. A store may drop a put silently, and then
    /// the ones there stay.
    fn put(&self, name: &str, bytes: &[u8]);
}

/// What a cached report returns beside its graph: the phase's meter totals
/// and, for a script, its warnings, written members, ingress evidence and
/// the generation its producer continues from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Side {
    pub totals: super::Charges,
    pub warnings: Vec<crate::typed::Warning>,
    pub written: Option<Vec<usize>>,
    pub ingress: Option<Assessment>,
    pub next_generation: u64,
}
crate::codec::codec_struct!(Side {
    totals,
    warnings,
    written,
    ingress,
    next_generation
});

// The cache is not a transfer quota: an entry is as large as its cold build,
// and the store is trusted like the binary, so nothing is charged. The run
// limits stay unbounded for the encode-side copiers that charge the run
// meter directly. The depth bound stays the transfer's.
pub(super) fn meter() -> Result<TransferMeter, TransferError> {
    super::transfer::new(TransferLimits {
        run: super::RunLimits {
            nodes: usize::MAX,
            edges: usize::MAX,
            members: usize::MAX,
            work: u64::MAX,
        },
        bytes: usize::MAX,
        payload: usize::MAX,
        allocations: usize::MAX,
        roots: usize::MAX,
        ..TransferLimits::default()
    })
    .map(TransferMeter::trusted)
}

/// Encode `value` with its side record over `base`, and the base that a
/// later entry over this one uses. `None` when the graph does not freeze or
/// is too deep to encode; such an entry is simply not stored.
pub fn encode<T: Product>(
    value: &T,
    side: &Side,
    base: Option<&Base>,
) -> Option<(Vec<u8>, Base)> {
    let mut meter = meter().ok()?;
    let (graph, next) = source::freeze_entry(value, base, &mut meter).ok()?;
    Some((graph.encode(base.map_or(0, Base::len), side)?, next))
}

/// Decode an entry that `encode` wrote over an equal `base`.
///
/// # Errors
///
/// Every malformed, truncated, foreign-version or wrong-base input, and a
/// graph the transfer reconstruction refuses.
pub fn decode<T: Product>(
    bytes: &[u8],
    base: Option<&Base>,
) -> Result<(T, Side, Base), DecodeError> {
    let (graph, side) =
        Graph::<T::Owned>::decode::<Side>(bytes, base.map_or(0, Base::len))?;
    let mut meter = meter().map_err(DecodeError::Thaw)?;
    let (value, next) = source::thaw_entry::<T>(graph, base, &mut meter)
        .map_err(DecodeError::Thaw)?;
    Ok((value, side, next))
}

/// Why a stored entry was not used. Every miss checks cold; none is a
/// diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss {
    /// The store has nothing under the name.
    Absent,
    /// Shorter than its header, or not a cache entry.
    Header,
    /// Written by another layout version.
    Format,
    /// An entry of another kind.
    Kind,
    /// Written by another build.
    Build,
    /// Written for other inputs.
    Key,
    /// Encoded over base entries other than the ones it was read over.
    Base,
    /// The payload is not as long as its header says.
    Length,
    /// The payload does not match its checksum.
    Checksum,
    /// The payload does not decode.
    Decode(DecodeError),
    /// The decoded script does not share its producer and context, or is
    /// not solely owned.
    Shared,
    /// The catalog is not one a cold publish into a fresh producer makes.
    Catalog,
    /// A stored total does not fit the limits; the cold check refuses.
    Misfit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Producer = 1,
    Context = 2,
    Script = 3,
    CheckedDeclarations = 4,
}
impl Kind {
    const fn label(self) -> &'static str {
        match self {
            Self::Producer => "producer",
            Self::Context => "context",
            Self::Script => "script",
            Self::CheckedDeclarations => "interface",
        }
    }
}

pub(super) type Digest = [u8; 32];

/// The payload checksum: a multiply-rotate sum over 64-bit words, seeded
/// with the length. Each step is a bijection of the sum and of the word,
/// so a change confined to one word always changes the checksum. It only
/// rejects torn and corrupt payloads; a forger who can write the store
/// can recompute any unkeyed checksum, so a cryptographic one would add
/// nothing there. Keys stay SHA-256, where a chosen collision would swap
/// programs between inputs.
fn checksum(bytes: &[u8]) -> u64 {
    const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
    let (words, tail) = bytes.as_chunks::<8>();
    let mut last = [0; 8];
    last[..tail.len()].copy_from_slice(tail);
    words
        .iter()
        .chain([&last])
        .fold(bytes.len() as u64, |sum, word| {
            (sum ^ u64::from_le_bytes(*word))
                .wrapping_mul(ODD)
                .rotate_left(29)
        })
}

/// Feeds `Debug` text into a digest without building the text.
struct Feed(Sha256);
impl core::fmt::Write for Feed {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.0.update(text.as_bytes());
        Ok(())
    }
}
// The derived `Debug` of declarations and syntax trees writes every field,
// documentation and parse errors included, which the transfer codec omits.
pub(super) fn debug_digest(value: &impl core::fmt::Debug) -> Digest {
    let mut feed = Feed(Sha256::new());
    // `Feed` never fails, and derived `Debug` fails only through it.
    let _ = core::fmt::write(&mut feed, format_args!("{value:?}"));
    feed.0.finish()
}

/// This build: the build script's digest of production sources for the
/// pipeline crates and `fipe-program`, the prelude, the standard library
/// and the root manifest (the package's own production sources and manifest
/// in an archive), compiler, target, profile, flags, cfg and features,
/// plus the configuration it cannot see.
fn build() -> Digest {
    let mut digest = Sha256::new();
    digest.update(env!("FIPE_BUILD_ID").as_bytes());
    digest.update(&[u8::from(cfg!(test)), u8::from(cfg!(debug_assertions))]);
    digest.finish()
}

/// A key over the kind, layout, build and then the inputs, field by field.
struct Key(Sha256);
impl Key {
    fn new(kind: Kind, build: &Digest) -> Self {
        let mut key = Self(Sha256::new());
        key.bytes(b"fipe-cache");
        key.uint(crate::codec::FORMAT);
        key.uint(kind as u64);
        key.0.update(build);
        key
    }
    fn uint(&mut self, value: u64) {
        self.0.update(&value.to_le_bytes());
    }
    fn bytes(&mut self, bytes: &[u8]) {
        self.uint(bytes.len() as u64);
        self.0.update(bytes);
    }
    fn limits(&mut self, limits: Limits) {
        let Limits {
            modules,
            members,
            nodes,
            work,
        } = limits;
        for value in [modules as u64, members as u64, nodes as u64, work] {
            self.uint(value);
        }
    }
    fn finish(self) -> Digest {
        self.0.finish()
    }
}

// Header: magic, format, kind, build, key, base count and checksums,
// payload length and payload checksum.
const MAGIC: &[u8; 8] = b"FIPECACH";

fn name(build: &Digest, kind: Kind, key: &Digest) -> String {
    let (build, key) = (sha256::hex(build), sha256::hex(key));
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    format!("{}/{}-{}", text(&build[..16]), kind.label(), text(&key))
}

/// The stored form of `payload`, and the payload's checksum.
pub(super) fn seal(
    kind: Kind,
    build: &Digest,
    key: &Digest,
    bases: &[u64],
    payload: &[u8],
) -> (Vec<u8>, u64) {
    let sum = checksum(payload);
    let mut bytes = Vec::with_capacity(payload.len() + 120);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&crate::codec::FORMAT.to_le_bytes());
    bytes.push(kind as u8);
    bytes.extend_from_slice(build);
    bytes.extend_from_slice(key);
    bytes.push(u8::try_from(bases.len()).unwrap_or(u8::MAX));
    for base in bases {
        bytes.extend_from_slice(&base.to_le_bytes());
    }
    bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&sum.to_le_bytes());
    bytes.extend_from_slice(payload);
    (bytes, sum)
}

/// The payload of a stored entry and its checksum, after every header
/// field matched the lookup and the payload matched its checksum.
pub(super) fn open<'a>(
    bytes: &'a [u8],
    kind: Kind,
    build: &Digest,
    key: &Digest,
    bases: &[u64],
) -> Result<(&'a [u8], u64), Miss> {
    let mut rest = bytes;
    let mut take = |length: usize| {
        if rest.len() < length {
            return Err(Miss::Header);
        }
        let (head, tail) = rest.split_at(length);
        rest = tail;
        Ok(head)
    };
    if take(MAGIC.len())? != MAGIC {
        return Err(Miss::Header);
    }
    if take(8)? != crate::codec::FORMAT.to_le_bytes() {
        return Err(Miss::Format);
    }
    if take(1)? != [kind as u8] {
        return Err(Miss::Kind);
    }
    if take(32)? != build {
        return Err(Miss::Build);
    }
    if take(32)? != key {
        return Err(Miss::Key);
    }
    if take(1)? != [u8::try_from(bases.len()).unwrap_or(u8::MAX)] {
        return Err(Miss::Base);
    }
    for base in bases {
        if take(8)? != base.to_le_bytes() {
            return Err(Miss::Base);
        }
    }
    let length = take(8)?;
    let stored = take(8)?;
    if length != (rest.len() as u64).to_le_bytes() {
        return Err(Miss::Length);
    }
    let sum = checksum(rest);
    if stored != sum.to_le_bytes() {
        return Err(Miss::Checksum);
    }
    Ok((rest, sum))
}

/// A script check's entries decoded over each other, not yet validated
/// against the limits or the producer's state.
pub(super) struct Decoded {
    pub(super) producer: Rc<Producer>,
    pub(super) producer_totals: Charges,
    pub(super) context: Rc<CheckedDeclarations>,
    pub(super) code: Rc<Code>,
    pub(super) side: Side,
}

/// The producer entry as the entries over it need it: its nodes and its
/// payload checksum.
pub(super) struct Producing {
    base: Base,
    sum: u64,
    /// The context entry over it of the scripts that bring no files, once
    /// it was read or put. These scripts have one context between them.
    plain: OnceCell<Context>,
}

/// A producer entry, decoded.
pub(super) struct Opened {
    pub(super) producer: Rc<Producer>,
    pub(super) totals: Charges,
    over: Producing,
}

/// Checked declarations, with their entry's nodes and payload checksum.
struct Context {
    checked: Rc<CheckedDeclarations>,
    base: Base,
    sum: u64,
}

/// The inputs a bound script prepares its library from: sources, roots
/// and bindings.
pub(super) type Library<'a> = (
    &'a [crate::library::Source<'a>],
    &'a [&'a str],
    &'a [crate::library::Binding<'a>],
);

/// Before the library of a bound key. No file count is this number, so
/// the key never shares a prefix with an unbound one.
const BOUND: u64 = u64::MAX;
/// In place of [`BOUND`] in the key of a prepared library that
/// `prepare_bound` refuses to prepare from what it kept. No bound key has
/// it, so a check that refuses those inputs never finds these entries.
const PREPARED_ONLY: u64 = u64::MAX - 1;

/// Few roots that select all of `sources`, which a preparation selected.
/// They may select them in another order; a key takes the sources in their
/// own order beside them. A root that a later source can have selected is
/// left out, so a library made from one root has that root here, and the
/// key is the one `fipe build` computes from it.
fn roots<'a>(sources: &[crate::library::Source<'a>]) -> Vec<&'a str> {
    let mut roots = Vec::new();
    for source in sources {
        let mut dependencies = source.dependencies;
        while let Some(at) = roots.last().and_then(|root| {
            dependencies
                .iter()
                .position(|dependency| dependency == root)
        }) {
            dependencies = &dependencies[..at];
            roots.pop();
        }
        roots.push(source.name);
    }
    roots
}

/// The names of a script check's three entries.
pub(super) struct Keys {
    build: Digest,
    producer: Digest,
    context: Digest,
    script: Digest,
    /// Whether the script brings no files.
    plain: bool,
}
impl Keys {
    /// Producer: the declarations and their checking limits. Context: also the
    /// files by stem and text, in order. Script: also the source, its home
    /// and the check options. Producer limits are not inputs: a hit is
    /// charged its stored totals against them instead.
    pub(super) fn script(
        declarations: &crate::decl::Declarations,
        files: &[(String, String)],
        source: &str,
        home: &str,
        options: crate::check::Options,
        limits: Limits,
    ) -> Self {
        let declarations = &debug_digest(declarations);
        Self::new(declarations, None, files, source, home, options, limits)
    }

    /// As [`Self::script`] over a library prepared from `library`: the
    /// context and script keys also take its sources with their
    /// dependencies, its roots and its bindings, in order. The producer
    /// is built from the declarations alone, so its key is the same.
    pub(super) fn bound(
        declarations: &crate::decl::Declarations,
        library: Library<'_>,
        files: &[(String, String)],
        source: &str,
        home: &str,
        options: crate::check::Options,
        limits: Limits,
    ) -> Self {
        Self::new(
            &debug_digest(declarations),
            Some((BOUND, library)),
            files,
            source,
            home,
            options,
            limits,
        )
    }

    /// As [`Self::bound`] for the sources of `prepared` in their order,
    /// its bindings, and roots that select the same sources. A preparation
    /// keeps a row of a selected owner when nothing selected the row's
    /// target, and refuses that row when the target is not among the
    /// sources at all; such a library has a key of its own.
    pub(super) fn prepared(
        prepared: &crate::library::Prepared,
        files: &[(String, String)],
        source: &str,
        home: &str,
        options: crate::check::Options,
        limits: Limits,
    ) -> Self {
        let declarations = &debug_digest(prepared.declarations());
        let prepared = Some(prepared);
        Self::digested(
            declarations,
            prepared,
            files,
            source,
            home,
            options,
            limits,
        )
    }

    /// As [`Self::script`], or [`Self::prepared`] when there is a library,
    /// for host declarations whose digest is `declarations`.
    pub(super) fn digested(
        declarations: &Digest,
        prepared: Option<&crate::library::Prepared>,
        files: &[(String, String)],
        source: &str,
        home: &str,
        options: crate::check::Options,
        limits: Limits,
    ) -> Self {
        let Some(prepared) = prepared else {
            return Self::new(
                declarations,
                None,
                files,
                source,
                home,
                options,
                limits,
            );
        };
        let dependencies: Vec<Vec<&str>> = prepared
            .sources()
            .map(|(name, _)| {
                prepared.dependencies(name).into_iter().flatten().collect()
            })
            .collect();
        let sources: Vec<_> = prepared
            .sources()
            .zip(&dependencies)
            .map(|((name, text), dependencies)| crate::library::Source {
                name,
                text,
                dependencies,
            })
            .collect();
        let bindings: Vec<_> = prepared.bindings().collect();
        let complete = bindings
            .iter()
            .all(|row| sources.iter().any(|source| source.name == row.target));
        let marker = if complete { BOUND } else { PREPARED_ONLY };
        Self::new(
            declarations,
            Some((marker, (&sources, &roots(&sources), &bindings))),
            files,
            source,
            home,
            options,
            limits,
        )
    }

    fn new(
        declarations: &Digest,
        library: Option<(u64, Library<'_>)>,
        files: &[(String, String)],
        source: &str,
        home: &str,
        options: crate::check::Options,
        limits: Limits,
    ) -> Self {
        let build = build();
        let producer = |kind| {
            let mut key = Key::new(kind, &build);
            key.0.update(declarations);
            key.limits(limits);
            key
        };
        let context = |kind| {
            let mut key = producer(kind);
            if let Some((marker, (sources, roots, bindings))) = library {
                key.uint(marker);
                key.uint(sources.len() as u64);
                for source in sources {
                    key.bytes(source.name.as_bytes());
                    key.bytes(source.text.as_bytes());
                    key.uint(source.dependencies.len() as u64);
                    for name in source.dependencies {
                        key.bytes(name.as_bytes());
                    }
                }
                key.uint(roots.len() as u64);
                for root in roots {
                    key.bytes(root.as_bytes());
                }
                key.uint(bindings.len() as u64);
                for row in bindings {
                    for name in [row.owner, row.local, row.target] {
                        key.bytes(name.as_bytes());
                    }
                }
            }
            key.uint(files.len() as u64);
            for (stem, text) in files {
                key.bytes(stem.as_bytes());
                key.bytes(text.as_bytes());
            }
            key
        };
        let mut script = context(Kind::Script);
        let crate::check::Options {
            strict,
            compile_budget,
        } = options;
        script.bytes(source.as_bytes());
        script.bytes(home.as_bytes());
        script.uint(u64::from(strict));
        script.uint(compile_budget);
        Self {
            producer: producer(Kind::Producer).finish(),
            context: context(Kind::Context).finish(),
            script: script.finish(),
            build,
            plain: files.is_empty(),
        }
    }
    const fn key(&self, kind: Kind) -> &Digest {
        match kind {
            Kind::Producer => &self.producer,
            Kind::Context => &self.context,
            Kind::Script | Kind::CheckedDeclarations => &self.script,
        }
    }
    pub(super) fn name(&self, kind: Kind) -> String {
        name(&self.build, kind, self.key(kind))
    }
    fn open<'a>(
        &self,
        bytes: &'a [u8],
        kind: Kind,
        bases: &[u64],
    ) -> Result<(&'a [u8], u64), Miss> {
        open(bytes, kind, &self.build, self.key(kind), bases)
    }
    fn put(
        &self,
        store: &dyn Store,
        kind: Kind,
        bases: &[u64],
        payload: &[u8],
    ) -> u64 {
        let (bytes, sum) =
            seal(kind, &self.build, self.key(kind), bases, payload);
        store.put(&self.name(kind), &bytes);
        sum
    }

    /// Read and decode the three entries, each over the ones before it.
    pub(super) fn load(&self, store: &dyn Store) -> Result<Decoded, Miss> {
        let opened = self.open_producer(store)?;
        let owner = Rc::clone(&opened.producer);
        self.load_over(store, &opened, owner)
    }

    /// Read and decode the producer entry.
    pub(super) fn open_producer(
        &self,
        store: &dyn Store,
    ) -> Result<Opened, Miss> {
        let bytes =
            store.get(&self.name(Kind::Producer)).ok_or(Miss::Absent)?;
        let (payload, sum) = self.open(&bytes, Kind::Producer, &[])?;
        let (producer, side, base) =
            decode::<Rc<Producer>>(payload, None).map_err(Miss::Decode)?;
        Ok(Opened {
            producer,
            totals: side.totals,
            over: Producing {
                base,
                sum,
                plain: OnceCell::new(),
            },
        })
    }

    /// Read and decode the context entry, unless `opened` has it, and the
    /// script entry, whose code then belongs to `producer`.
    pub(super) fn load_over(
        &self,
        store: &dyn Store,
        opened: &Opened,
        producer: Rc<Producer>,
    ) -> Result<Decoded, Miss> {
        let over = &opened.over;
        let read;
        let context = match over.plain.get().filter(|_| self.plain) {
            Some(kept) => kept,
            None if self.plain => {
                let context = self.read_context(store, over)?;
                over.plain.get_or_init(|| context)
            }
            None => {
                read = self.read_context(store, over)?;
                &read
            }
        };
        // Deferred to 03.8 U4 (the edit loop): an edited script finds the
        // producer and context here but no script entry, and checks cold.
        // Checking it against the decoded, narrowed producer and context
        // needs a proof that it charges exactly the cold totals.
        let bytes = store.get(&self.name(Kind::Script)).ok_or(Miss::Absent)?;
        let (payload, _) =
            self.open(&bytes, Kind::Script, &[over.sum, context.sum])?;
        let owned = context.base.owned_by(&producer);
        let base = owned.as_ref().unwrap_or(&context.base);
        let (code, side, _) =
            decode::<Rc<Code>>(payload, Some(base)).map_err(Miss::Decode)?;
        Ok(Decoded {
            producer,
            producer_totals: opened.totals,
            context: Rc::clone(&context.checked),
            code,
            side,
        })
    }

    /// Read and decode the context entry over the producer entry `over`.
    fn read_context(
        &self,
        store: &dyn Store,
        over: &Producing,
    ) -> Result<Context, Miss> {
        let bytes = store.get(&self.name(Kind::Context)).ok_or(Miss::Absent)?;
        let (payload, sum) = self.open(&bytes, Kind::Context, &[over.sum])?;
        let (checked, _, base) =
            decode::<Rc<CheckedDeclarations>>(payload, Some(&over.base))
                .map_err(Miss::Decode)?;
        Ok(Context { checked, base, sum })
    }

    /// Put a fresh producer's entry, before anything publishes into it.
    pub(super) fn put_producer(
        &self,
        store: &dyn Store,
        producer: &Rc<Producer>,
        totals: Charges,
    ) -> Option<Producing> {
        let side = Side {
            totals,
            ..Side::default()
        };
        let (payload, base) = encode(producer, &side, None)?;
        let sum = self.put(store, Kind::Producer, &[], &payload);
        Some(Producing {
            base,
            sum,
            plain: OnceCell::new(),
        })
    }

    /// Put the context and script entries of a diagnostic-free publish
    /// over the producer entry `over`. The context entry is not put again
    /// when `over` keeps it.
    pub(super) fn put_script(
        &self,
        store: &dyn Store,
        over: &Producing,
        code: &Rc<Code>,
        side: &Side,
    ) {
        let checked = &code.catalog.checked_declarations;
        let kept = over
            .plain
            .get()
            .filter(|kept| Rc::ptr_eq(&kept.checked, checked));
        let made = match kept {
            Some(_) => None,
            None => self.put_context(store, over, checked),
        };
        let Some(context) = kept.or(made.as_ref()) else {
            return;
        };
        let owned = context.base.owned_by(&code.owner);
        let base = owned.as_ref().unwrap_or(&context.base);
        if let Some((script, _)) = encode(code, side, Some(base)) {
            let bases = [over.sum, context.sum];
            self.put(store, Kind::Script, &bases, &script);
        }
        if let Some(made) = made.filter(|_| self.plain) {
            let _ = over.plain.set(made);
        }
    }

    /// Put the context entry of `checked` over the producer entry `over`.
    fn put_context(
        &self,
        store: &dyn Store,
        over: &Producing,
        checked: &Rc<CheckedDeclarations>,
    ) -> Option<Context> {
        let (payload, base) =
            encode(checked, &Side::default(), Some(&over.base))?;
        Some(Context {
            checked: Rc::clone(checked),
            base,
            sum: self.put(store, Kind::Context, &[over.sum], &payload),
        })
    }
}

/// The key for [`CheckedDeclarations::check`] includes the declarations,
/// the files in order (stem and syntax tree), and the limits.
pub(super) struct CheckedDeclarationsKey {
    build: Digest,
    key: Digest,
}
impl CheckedDeclarationsKey {
    pub(super) fn new(
        declarations: &crate::decl::Declarations,
        files: &[(String, crate::ast::Module)],
        limits: Limits,
    ) -> Self {
        let build = build();
        let mut key = Key::new(Kind::CheckedDeclarations, &build);
        key.0.update(&debug_digest(declarations));
        key.limits(limits);
        key.uint(files.len() as u64);
        for (stem, module) in files {
            key.bytes(stem.as_bytes());
            key.0.update(&debug_digest(module));
        }
        Self {
            key: key.finish(),
            build,
        }
    }
    pub(super) fn name(&self) -> String {
        name(&self.build, Kind::CheckedDeclarations, &self.key)
    }
    pub(super) fn load(
        &self,
        store: &dyn Store,
    ) -> Result<CheckedDeclarations, Miss> {
        let bytes = store.get(&self.name()).ok_or(Miss::Absent)?;
        let (payload, _) = open(
            &bytes,
            Kind::CheckedDeclarations,
            &self.build,
            &self.key,
            &[],
        )?;
        let (checked_declarations, ..) =
            decode::<Rc<CheckedDeclarations>>(payload, None)
                .map_err(Miss::Decode)?;
        Ok(CheckedDeclarations::clone(&checked_declarations))
    }
    pub(super) fn put(
        &self,
        store: &dyn Store,
        checked_declarations: &CheckedDeclarations,
    ) {
        let checked_declarations = Rc::new(checked_declarations.clone());
        if let Some((payload, _)) =
            encode(&checked_declarations, &Side::default(), None)
        {
            let (bytes, _) = seal(
                Kind::CheckedDeclarations,
                &self.build,
                &self.key,
                &[],
                &payload,
            );
            store.put(&self.name(), &bytes);
        }
    }
}

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod tests;
