#![deny(clippy::wildcard_enum_match_arm)]

//! `.fipei` interface artifacts: a package's public declarations as inert
//! text, framed for tools that inspect an interface without its sources.
//!
//! [`InterfaceArtifact::parse`] validates the version 1 framing and the
//! descriptive relations between its records (order, spans, indices) and
//! returns a view that borrows the input. It does not check that the
//! declarations are well-typed Fipe or that the source digests are
//! truthful: only the original checked producer can pair an artifact with
//! its sources. The trailing SHA-256 detects damage; anyone can recompute
//! it, so it never names an origin or grants anything.
//!
//! Layout (integers unsigned little-endian; `T` is a `u32` byte length
//! and that many bytes of UTF-8; `R(X)` is a `u32` byte length framing
//! exactly one `X`; arrays are a `u32` count and their elements):
//!
//! ```text
//! header  magic "FIPEI\0\r\n", major u16 = 1, minor u16 = 0,
//!         flags u32 = 0, total_bytes u64, encoding u32 = 1,
//!         reserved u32 = 0                                 (32 bytes)
//! payload T package; u64 revision;
//!         u32 count, R(Source)[count]; u32 count, R(Member)[count];
//!         u32 count, R(Export)[count]
//! tail    SHA-256 of every preceding byte                  (32 bytes)
//!
//! Source = u8 origin; T name; u64 revision; [u8; 32] digest;
//!          T declarations
//! Member = u32 source; u8 kind; T name; u32 original_start, original_end,
//!          declaration_start, declaration_end, signature_start,
//!          signature_end, docs_start, docs_end;
//!          u32 count, u32 dependency[count]
//! Export = T path; u32 member
//! ```
use crate::codec::sha256::Sha256;
use crate::error::{art, Entry, Kind};
use crate::meter;
use alloc::vec::Vec;
use core::{fmt, mem::size_of, ops::Range};

const MAGIC: &[u8; 8] = b"FIPEI\0\r\n";
const HEADER: usize = 32;
const TAIL: usize = 32;
/// The fewest bytes one framed record can take: its frame, then a source
/// (origin, two empty texts, revision, digest), a member (source, kind,
/// empty name, eight offsets, empty dependencies) or an export.
const MIN_SOURCE: usize = 4 + 1 + 4 + 8 + 32 + 4;
const MIN_MEMBER: usize = 4 + 4 + 1 + 4 + 8 * 4 + 4;
const MIN_EXPORT: usize = 4 + 4 + 4;

/// Ceilings for one parse. Each is checked before the input can make the
/// parser read, keep or allocate past it; callers may tighten them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtifactLimits {
    /// Bytes in the whole artifact, header and tail included.
    pub bytes: usize,
    /// Sources.
    pub sources: usize,
    /// Members.
    pub members: usize,
    /// Exports.
    pub exports: usize,
    /// Bytes in each package, source, member or export name.
    pub name: usize,
    /// Bytes in one source's declaration text.
    pub declaration: usize,
    /// Bytes of declaration text across all sources.
    pub declarations: usize,
    /// Dependencies across all members.
    pub dependencies: usize,
    /// Bytes the returned view's descriptor tables may reserve: the size of
    /// each [`Source`], [`Member`] and [`Export`], and four per dependency.
    pub allocations: usize,
}
impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            bytes: 64 * 1024 * 1024,
            sources: 1024,
            members: 65_536,
            exports: 65_536,
            name: 4 * 1024,
            declaration: 1024 * 1024,
            declarations: 32 * 1024 * 1024,
            dependencies: 4 * 1024 * 1024,
            allocations: 128 * 1024 * 1024,
        }
    }
}

/// Why bytes are not a version 1 interface artifact. `at` is the offset in
/// the input of the field, record or byte that was refused.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactError {
    /// The input does not start with the `.fipei` magic.
    WrongKind,
    /// The artifact has another major or minor version.
    Version,
    /// The text encoding is not UTF-8 (1).
    Encoding,
    /// The flags or the reserved header field are not zero.
    Flags,
    /// The input, a record or a count ends early or runs past its frame,
    /// or bytes are left over.
    Length { at: u64 },
    /// A text is not UTF-8, or a name holds a NUL.
    Utf8 { at: u64 },
    /// Sources, members, exports or a member's dependencies are not in
    /// strictly increasing order.
    Order { at: u64 },
    /// A tag, revision or index names nothing: an unknown origin or member
    /// kind, a zero revision, a source, member or dependency index out of
    /// range, or an export of a contract dependency.
    Reference { at: u64 },
    /// A span is reversed, leaves its declaration text or splits a UTF-8
    /// character; a signature lies outside its declaration or is empty
    /// for a disclosed member; or absent docs are not `0..0`.
    Span { at: u64 },
    /// The tail is not the SHA-256 of the bytes before it.
    Integrity,
    /// A ceiling in [`ArtifactLimits`] was reached.
    Limit { at: u64 },
}
impl fmt::Display for ArtifactError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, at) = match *self {
            Self::WrongKind => ("not an interface artifact", None),
            Self::Version => ("unsupported interface artifact version", None),
            Self::Encoding => ("unsupported interface artifact encoding", None),
            Self::Flags => ("nonzero interface artifact flags", None),
            Self::Length { at } => ("interface artifact length", Some(at)),
            Self::Utf8 { at } => ("invalid interface artifact text", Some(at)),
            Self::Order { at } => ("interface artifact order", Some(at)),
            Self::Reference { at } => {
                ("invalid interface artifact reference", Some(at))
            }
            Self::Span { at } => ("invalid interface artifact span", Some(at)),
            Self::Integrity => ("interface artifact digest mismatch", None),
            Self::Limit { at } => ("interface artifact limit", Some(at)),
        };
        formatter.write_str(what)?;
        at.map_or(Ok(()), |at| write!(formatter, " at byte {at}"))
    }
}
impl core::error::Error for ArtifactError {}

impl ArtifactError {
    /// The catalogue label and the same detail as `Display`.
    ///
    /// ```
    /// use fipe_base::artifact::{ArtifactLimits, InterfaceArtifact};
    /// let error = InterfaceArtifact::parse(b"FIPEI\0\r\n", ArtifactLimits::default())
    ///     .unwrap_err();
    /// assert_eq!(
    ///     error.diagnostic().to_string(),
    ///     "error[ART005] artifact.length: interface artifact length at byte 8"
    /// );
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }

    /// The catalogue entry for this reader error.
    ///
    /// ```
    /// use fipe_base::artifact::ArtifactError;
    /// assert_eq!(ArtifactError::Version.entry().code, "artifact.version");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::WrongKind => &art::WRONG_KIND,
            Self::Version => &art::VERSION,
            Self::Encoding => &art::ENCODING,
            Self::Flags => &art::FLAGS,
            Self::Length { .. } => &art::LENGTH,
            Self::Utf8 { .. } => &art::UTF8,
            Self::Order { .. } => &art::ORDER,
            Self::Reference { .. } => &art::REFERENCE,
            Self::Span { .. } => &art::SPAN,
            Self::Integrity => &art::TAIL_MISMATCH,
            Self::Limit { .. } => &art::LIMIT,
        }
    }

    /// The diagnostic kind of this reader error.
    ///
    /// ```
    /// use fipe_base::{artifact::ArtifactError, error::Kind};
    /// assert_eq!(ArtifactError::Limit { at: 32 }.kind(), Kind::Limit);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

/// Why a package's interface could not be written.
///
/// ```
/// use fipe_base::artifact::WriteError;
/// let error = WriteError::Export { index: 2 };
/// assert_eq!(error.entry().id, "ART013");
/// assert_eq!(error.to_string(), "interface export 2 is repeated or names no public member");
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The package name is empty or holds a NUL.
    Package,
    /// The export at `index` (counted from zero, in the order given) is a
    /// repeated, malformed, private or unknown path, or names a helper.
    Export { index: usize },
    /// A source does not parse from its retained text to the module the
    /// owner holds, or its name is one the reader refuses. `export` is the
    /// first export whose path starts with the name of that source and a
    /// dot; when there is none (a path through a public `use` of another
    /// module), it is the number of exports.
    Unretained { export: usize },
    /// The earlier interface belongs to another package.
    Lineage,
    /// The package revision cannot advance past the earlier one.
    Exhausted,
    /// The output, or a source span, would pass a ceiling.
    Limit,
    /// The declarations do not check, or checking passed its limits.
    Interface(meter::declarations::Error),
}
impl fmt::Display for WriteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Package => formatter.write_str("invalid interface package"),
            Self::Export { index } => {
                write!(
                formatter,
                "interface export {index} is repeated or names no public member"
            )
            }
            Self::Unretained { export } => write!(
                formatter,
                "source reached by interface export {export} does not match its text"
            ),
            Self::Lineage => formatter
                .write_str("earlier interface belongs to another package"),
            Self::Exhausted => {
                formatter.write_str("interface package revision exhausted")
            }
            Self::Limit => formatter.write_str("interface output limit"),
            Self::Interface(error) => error.fmt(formatter),
        }
    }
}
impl core::error::Error for WriteError {}

impl WriteError {
    /// The catalogue label and the same detail as `Display`.
    ///
    /// ```
    /// use fipe_base::artifact::WriteError;
    /// assert_eq!(
    ///     WriteError::Lineage.diagnostic().to_string(),
    ///     "error[ART015] artifact.lineage: earlier interface belongs to another package"
    /// );
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }

    /// The catalogue entry for this writer error; an `Interface` error
    /// passes on the entry of its own cause.
    ///
    /// ```
    /// use fipe_base::artifact::WriteError;
    /// assert_eq!(WriteError::Exhausted.entry().code, "artifact.exhausted");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Package => &art::PACKAGE,
            Self::Export { .. } => &art::EXPORT,
            Self::Unretained { .. } => &art::UNRETAINED,
            Self::Lineage => &art::LINEAGE,
            Self::Exhausted => &art::EXHAUSTED,
            Self::Limit => &art::OUTPUT_LIMIT,
            Self::Interface(error) => error.entry(),
        }
    }

    /// The diagnostic kind of this writer error.
    ///
    /// ```
    /// use fipe_base::{artifact::WriteError, error::Kind};
    /// assert_eq!(WriteError::Limit.kind(), Kind::Limit);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

/// Why an interface file does not belong to the package an owner holds.
///
/// `index` counts from zero in the list of the interface file that is
/// checked; it equals the length of that list when the owner has a record
/// the file lacks.
///
/// ```
/// use fipe_base::artifact::PairError;
/// let error = PairError::Source { index: 1 };
/// assert_eq!(error.entry().id, "ART020");
/// let text = "interface source 1 differs from the owner's";
/// assert_eq!(error.to_string(), text);
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    /// The interface names another package than the one asked for.
    Package,
    /// The interface has another revision than the one asked for.
    Revision,
    /// The first source record the owner writes differently.
    Source { index: usize },
    /// The first member record the owner writes differently.
    Member { index: usize },
    /// The export at `index` names no public member of the owner, or the
    /// owner writes its record differently.
    Export { index: usize },
    /// The owner could not write its interface again.
    Write(WriteError),
}
impl fmt::Display for PairError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Package => {
                formatter.write_str("interface belongs to another package")
            }
            Self::Revision => formatter
                .write_str("interface revision differs from the one asked for"),
            Self::Source { index } => write!(
                formatter,
                "interface source {index} differs from the owner's"
            ),
            Self::Member { index } => write!(
                formatter,
                "interface member {index} differs from the owner's"
            ),
            Self::Export { index } => write!(
                formatter,
                "interface export {index} differs from the owner's \
                 or is missing"
            ),
            Self::Write(error) => error.fmt(formatter),
        }
    }
}
impl core::error::Error for PairError {}

impl PairError {
    /// The catalogue label and the same detail as `Display`.
    ///
    /// ```
    /// use fipe_base::artifact::PairError;
    /// let line = "error[ART018] artifact.pair-package: \
    ///             interface belongs to another package";
    /// assert_eq!(PairError::Package.diagnostic().to_string(), line);
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }

    /// The catalogue entry for this pairing error; a `Write` error passes
    /// on the entry of its own cause.
    ///
    /// ```
    /// use fipe_base::artifact::PairError;
    /// assert_eq!(PairError::Revision.entry().code, "artifact.pair-revision");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Package => &art::PAIR_PACKAGE,
            Self::Revision => &art::PAIR_REVISION,
            Self::Source { .. } => &art::PAIR_SOURCE,
            Self::Member { .. } => &art::PAIR_MEMBER,
            Self::Export { .. } => &art::PAIR_EXPORT,
            Self::Write(error) => error.entry(),
        }
    }

    /// The diagnostic kind of this pairing error.
    ///
    /// ```
    /// use fipe_base::{artifact::PairError, error::Kind};
    /// assert_eq!(PairError::Member { index: 0 }.kind(), Kind::Refused);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

/// A validated `.fipei` artifact that borrows its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceArtifact<'a> {
    package: &'a str,
    revision: u64,
    sources: Vec<Source<'a>>,
    members: Vec<Member<'a>>,
    exports: Vec<Export<'a>>,
}

/// One source the interface describes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source<'a> {
    pub origin: SourceOrigin,
    /// The canonical source name, as the producer named it.
    pub name: &'a str,
    /// The producer's nonzero revision of this source.
    pub revision: u64,
    /// The SHA-256 the producer recorded for the whole original source.
    pub digest: [u8; 32],
    /// Public declarations and their documentation, without private
    /// bodies. Members' spans index this text.
    pub declarations: &'a str,
}

/// Where a source came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceOrigin {
    Prelude,
    Commands,
    Host,
    File,
}

/// One declared member. Its `declaration`, `signature` and `docs` index
/// its source's [`Source::declarations`]; `original` is a byte range of
/// the original source, which only the producer can check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member<'a> {
    /// The index of its source.
    pub source: u32,
    pub kind: MemberKind,
    /// The original qualified name, never an alias.
    pub name: &'a str,
    pub original: Range<u32>,
    /// Empty only for an undisclosed [`MemberKind::ContractDependency`].
    pub declaration: Range<u32>,
    /// Within `declaration`.
    pub signature: Range<u32>,
    /// `0..0` when absent.
    pub docs: Range<u32>,
    /// Indices of the members its contract refers to, strictly increasing.
    /// Cycles are legal.
    pub dependencies: Vec<u32>,
}

/// What a member declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberKind {
    Value,
    Type,
    ResourceType,
    Constructor,
    Method,
    /// A helper a contract refers to; its text may be undisclosed.
    ContractDependency,
}

/// A public path and the member it names; aliases share a member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export<'a> {
    pub path: &'a str,
    pub member: u32,
}

impl<'a> InterfaceArtifact<'a> {
    /// Validates `bytes` as a version 1 artifact within `limits`.
    ///
    /// # Errors
    ///
    /// Refuses malformed, truncated, damaged, oversized or other-version
    /// input; see [`ArtifactError`].
    pub fn parse(
        bytes: &'a [u8],
        limits: ArtifactLimits,
    ) -> Result<Self, ArtifactError> {
        if bytes.len() > limits.bytes {
            return Err(ArtifactError::Limit {
                at: offset(limits.bytes),
            });
        }
        let end = header(bytes)?;
        let mut digest = Sha256::new();
        digest.update(&bytes[..end]);
        if digest.finish()[..] != bytes[end..] {
            return Err(ArtifactError::Integrity);
        }
        Parser {
            reader: Reader {
                bytes,
                at: HEADER,
                end,
            },
            limits,
            allocated: 0,
            declarations: 0,
            dependencies: 0,
        }
        .payload()
    }
    #[must_use]
    pub const fn package(&self) -> &'a str {
        self.package
    }
    /// The producer's nonzero revision of the package.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
    /// Sources in increasing `(origin, name)` order.
    #[must_use]
    pub fn sources(&self) -> &[Source<'a>] {
        &self.sources
    }
    /// Members in increasing `(source, original, kind, name)` order.
    #[must_use]
    pub fn members(&self) -> &[Member<'a>] {
        &self.members
    }
    /// Exports in increasing path order.
    #[must_use]
    pub fn exports(&self) -> &[Export<'a>] {
        &self.exports
    }
    /// Always true: integrity is damage detection, never origin authority.
    #[must_use]
    pub const fn unverified_origin(&self) -> bool {
        true
    }
}

/// Checks the header and returns where the tail starts.
fn header(bytes: &[u8]) -> Result<usize, ArtifactError> {
    let mut reader = Reader {
        bytes,
        at: 0,
        end: bytes.len(),
    };
    if reader.take(8)? != MAGIC {
        return Err(ArtifactError::WrongKind);
    }
    if (reader.u16()?, reader.u16()?) != (1, 0) {
        return Err(ArtifactError::Version);
    }
    if reader.u32()? != 0 {
        return Err(ArtifactError::Flags);
    }
    let total_at = reader.at;
    let total = reader.u64()?;
    if reader.u32()? != 1 {
        return Err(ArtifactError::Encoding);
    }
    if reader.u32()? != 0 {
        return Err(ArtifactError::Flags);
    }
    if usize::try_from(total).ok() != Some(bytes.len())
        || bytes.len() < HEADER + TAIL
    {
        return Err(ArtifactError::Length {
            at: offset(total_at),
        });
    }
    Ok(bytes.len() - TAIL)
}

const fn offset(at: usize) -> u64 {
    // ponytail: usize is at most 64 bits on every supported target.
    at as u64
}

/// A cursor over `bytes[at..end]` that reports absolute offsets.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    end: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], ArtifactError> {
        let short = ArtifactError::Length {
            at: offset(self.at),
        };
        let end = self.at.checked_add(length).ok_or(short)?;
        if end > self.end {
            return Err(short);
        }
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], ArtifactError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }
    fn u8(&mut self) -> Result<u8, ArtifactError> {
        Ok(self.array::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, ArtifactError> {
        self.array().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Result<u32, ArtifactError> {
        self.array().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Result<u64, ArtifactError> {
        self.array().map(u64::from_le_bytes)
    }
    /// A length or count, refused past `limit` before anything is read.
    fn size(&mut self, limit: usize) -> Result<usize, ArtifactError> {
        let at = offset(self.at);
        let size = usize::try_from(self.u32()?)
            .ok()
            .filter(|&size| size <= limit);
        size.ok_or(ArtifactError::Limit { at })
    }
    /// A count of elements of at least `least` bytes each that must fit in
    /// what is left of the frame, so nothing is reserved for absent bytes.
    fn count(
        &mut self,
        limit: usize,
        least: usize,
    ) -> Result<usize, ArtifactError> {
        let at = self.at;
        let count = self.size(limit)?;
        if count
            .checked_mul(least)
            .is_none_or(|need| need > self.end - self.at)
        {
            return Err(ArtifactError::Length { at: offset(at) });
        }
        Ok(count)
    }
    fn text(&mut self, limit: usize) -> Result<&'a str, ArtifactError> {
        let length = self.size(limit)?;
        let start = self.at;
        let bytes = self.take(length)?;
        core::str::from_utf8(bytes).map_err(|error| ArtifactError::Utf8 {
            at: offset(start + error.valid_up_to()),
        })
    }
    /// A text that names something, so it holds no NUL.
    fn name(&mut self, limit: usize) -> Result<&'a str, ArtifactError> {
        let start = self.at + 4;
        let name = self.text(limit)?;
        name.bytes()
            .position(|byte| byte == 0)
            .map_or(Ok(name), |nul| {
                Err(ArtifactError::Utf8 {
                    at: offset(start + nul),
                })
            })
    }
    fn revision(&mut self) -> Result<u64, ArtifactError> {
        let at = self.at;
        match self.u64()? {
            0 => Err(ArtifactError::Reference { at: offset(at) }),
            revision => Ok(revision),
        }
    }
    fn index(&mut self, count: usize) -> Result<u32, ArtifactError> {
        let at = self.at;
        let index = self.u32()?;
        if usize::try_from(index).is_ok_and(|index| index < count) {
            Ok(index)
        } else {
            Err(ArtifactError::Reference { at: offset(at) })
        }
    }
    fn range(&mut self) -> Result<(usize, Range<u32>), ArtifactError> {
        let at = self.at;
        let range = self.u32()?..self.u32()?;
        if range.start > range.end {
            return Err(ArtifactError::Span { at: offset(at) });
        }
        Ok((at, range))
    }
    /// Narrows to one `R(X)` frame; `close` requires it fully consumed.
    fn frame(&mut self) -> Result<Self, ArtifactError> {
        let length = self.size(usize::MAX)?;
        let at = self.at;
        self.take(length)?;
        Ok(Self {
            bytes: self.bytes,
            at,
            end: self.at,
        })
    }
    const fn close(&self) -> Result<(), ArtifactError> {
        if self.at == self.end {
            Ok(())
        } else {
            Err(ArtifactError::Length {
                at: offset(self.at),
            })
        }
    }
}

struct Parser<'a> {
    reader: Reader<'a>,
    limits: ArtifactLimits,
    allocated: usize,
    declarations: usize,
    dependencies: usize,
}
impl<'a> Parser<'a> {
    fn payload(mut self) -> Result<InterfaceArtifact<'a>, ArtifactError> {
        let package = self.reader.name(self.limits.name)?;
        let revision = self.reader.revision()?;
        let count = self.reader.count(self.limits.sources, MIN_SOURCE)?;
        let mut sources = self.reserve::<Source<'_>>(count)?;
        for _ in 0..count {
            let at = self.reader.at;
            let source = self.source()?;
            if sources.last().is_some_and(|last: &Source<'_>| {
                (last.origin as u8, last.name.as_bytes())
                    >= (source.origin as u8, source.name.as_bytes())
            }) {
                return Err(ArtifactError::Order { at: offset(at) });
            }
            sources.push(source);
        }
        let count = self.reader.count(self.limits.members, MIN_MEMBER)?;
        let mut members = self.reserve::<Member<'_>>(count)?;
        for _ in 0..count {
            let at = self.reader.at;
            let member = self.member(&sources, count)?;
            if members.last().is_some_and(|last| key(last) >= key(&member)) {
                return Err(ArtifactError::Order { at: offset(at) });
            }
            members.push(member);
        }
        let count = self.reader.count(self.limits.exports, MIN_EXPORT)?;
        let mut exports = self.reserve::<Export<'_>>(count)?;
        for _ in 0..count {
            let at = self.reader.at;
            let export = self.export(&members)?;
            if exports.last().is_some_and(|last: &Export<'_>| {
                last.path.as_bytes() >= export.path.as_bytes()
            }) {
                return Err(ArtifactError::Order { at: offset(at) });
            }
            exports.push(export);
        }
        self.reader.close()?;
        Ok(InterfaceArtifact {
            package,
            revision,
            sources,
            members,
            exports,
        })
    }

    /// Charges `count` elements against the allocation ceiling, then
    /// reserves them.
    fn reserve<T>(&mut self, count: usize) -> Result<Vec<T>, ArtifactError> {
        let at = offset(self.reader.at);
        self.allocated = count
            .checked_mul(size_of::<T>())
            .and_then(|bytes| self.allocated.checked_add(bytes))
            .filter(|&total| total <= self.limits.allocations)
            .ok_or(ArtifactError::Limit { at })?;
        Ok(Vec::with_capacity(count))
    }

    fn source(&mut self) -> Result<Source<'a>, ArtifactError> {
        let mut frame = self.reader.frame()?;
        let at = frame.at;
        let origin = match frame.u8()? {
            0 => SourceOrigin::Prelude,
            1 => SourceOrigin::Commands,
            2 => SourceOrigin::Host,
            3 => SourceOrigin::File,
            _ => return Err(ArtifactError::Reference { at: offset(at) }),
        };
        let name = frame.name(self.limits.name)?;
        let revision = frame.revision()?;
        let digest = frame.array()?;
        let at = offset(frame.at);
        let declarations = frame.text(self.limits.declaration)?;
        self.declarations = self
            .declarations
            .checked_add(declarations.len())
            .filter(|&total| total <= self.limits.declarations)
            .ok_or(ArtifactError::Limit { at })?;
        frame.close()?;
        Ok(Source {
            origin,
            name,
            revision,
            digest,
            declarations,
        })
    }

    fn member(
        &mut self,
        sources: &[Source<'a>],
        members: usize,
    ) -> Result<Member<'a>, ArtifactError> {
        let mut frame = self.reader.frame()?;
        let source = frame.index(sources.len())?;
        let text = sources[source as usize].declarations;
        let at = frame.at;
        let kind = match frame.u8()? {
            0 => MemberKind::Value,
            1 => MemberKind::Type,
            2 => MemberKind::ResourceType,
            3 => MemberKind::Constructor,
            4 => MemberKind::Method,
            5 => MemberKind::ContractDependency,
            _ => return Err(ArtifactError::Reference { at: offset(at) }),
        };
        let name = frame.name(self.limits.name)?;
        let (_, original) = frame.range()?;
        let (at, declaration) = frame.range()?;
        within(text, &declaration, at)?;
        let (at, signature) = frame.range()?;
        within(text, &signature, at)?;
        let disclosed = kind != MemberKind::ContractDependency;
        if signature.start < declaration.start
            || signature.end > declaration.end
            || (disclosed && signature.is_empty())
        {
            return Err(ArtifactError::Span { at: offset(at) });
        }
        let (at, docs) = frame.range()?;
        within(text, &docs, at)?;
        if docs.is_empty() && docs.start != 0 {
            return Err(ArtifactError::Span { at: offset(at) });
        }
        let at = offset(frame.at);
        let count = frame.count(usize::MAX, 4)?;
        self.dependencies = self
            .dependencies
            .checked_add(count)
            .filter(|&total| total <= self.limits.dependencies)
            .ok_or(ArtifactError::Limit { at })?;
        let mut dependencies = self.reserve::<u32>(count)?;
        for _ in 0..count {
            let at = frame.at;
            let dependency = frame.index(members)?;
            if dependencies.last().is_some_and(|&last| last >= dependency) {
                return Err(ArtifactError::Order { at: offset(at) });
            }
            dependencies.push(dependency);
        }
        frame.close()?;
        Ok(Member {
            source,
            kind,
            name,
            original,
            declaration,
            signature,
            docs,
            dependencies,
        })
    }

    fn export(
        &mut self,
        members: &[Member<'a>],
    ) -> Result<Export<'a>, ArtifactError> {
        let mut frame = self.reader.frame()?;
        let path = frame.name(self.limits.name)?;
        let at = frame.at;
        let member = frame.index(members.len())?;
        if members[member as usize].kind == MemberKind::ContractDependency {
            return Err(ArtifactError::Reference { at: offset(at) });
        }
        frame.close()?;
        Ok(Export { path, member })
    }
}

const fn key<'m>(member: &'m Member<'_>) -> (u32, u32, u32, u8, &'m [u8]) {
    (
        member.source,
        member.original.start,
        member.original.end,
        member.kind as u8,
        member.name.as_bytes(),
    )
}

/// Requires `span` to lie in `text` on character boundaries.
fn within(
    text: &str,
    span: &Range<u32>,
    at: usize,
) -> Result<(), ArtifactError> {
    let inside = |index: u32| {
        usize::try_from(index).is_ok_and(|index| text.is_char_boundary(index))
    };
    if inside(span.start) && inside(span.end) {
        Ok(())
    } else {
        Err(ArtifactError::Span { at: offset(at) })
    }
}

#[cfg(test)]
#[path = "artifact_tests.rs"]
mod tests;
