//! `.fipec` checkpoints: a captured machine environment in contract 14's
//! version 1 framing, around the transfer graph codec.
//!
//! Layout (integers unsigned little-endian; `B` is a `u32` byte length and
//! that many bytes; `S` is a `B` of UTF-8):
//!
//! ```text
//! header   magic "FIPEC\0\r\n", major u16 = 1, minor u16 = 0,
//!          flags u32 = 0, total_bytes u64, section_count u32,
//!          reserved u32 = 0                                  (32 bytes)
//! section  tag u16, flags u16, reserved u32 = 0, payload_bytes u64,
//!          then exactly payload_bytes
//! 1        S schema "fipe.checkpoint", S build, S graph_abi,
//!          S catalog_label, then seven empty lists (u32 0 each)
//! 2        three empty lists
//! 3        B the transfer graph
//! 4        four empty lists
//! 5        B the caller's provider bytes
//! 6        SHA-256 of every byte before this section's header
//! ```
//!
//! Sections 1 to 5 have flags 1. Extensions (flags 0, distinct tags
//! 32768..=65535 in increasing order) may follow 5 and are skipped; none
//! is written. Section 6 is `(6, 1, 0, 32)` and ends the file.
//!
//! Section 6 detects damage, never origin: anyone can recompute it. Only a
//! [`Seal`] that this process's encoder minted over exactly the bytes lets
//! them be decoded for restore.
use super::{
    cache::{self, sha256::Sha256},
    producer::Producer,
    transfer::{Capture, Meter},
    CheckedMachine, RunError, TransferBound, TransferError, TransferLimits,
};
use alloc::{rc::Weak, string::String, vec::Vec};
use core::ops::Range;

const MAGIC: &[u8; 8] = b"FIPEC\0\r\n";
const SCHEMA: &str = "fipe.checkpoint";
const HEADER: usize = 32;
const SECTION: usize = 16;
const DIGEST: u16 = 6;
const EXTENSIONS: u16 = 0x8000;
/// Empty descriptor lists in sections 1, 2 and 4.
const EMPTY: [usize; 3] = [7, 3, 4];

/// Ceilings for one checkpoint save, inspection or decode. Callers may
/// tighten them.
///
/// The container's own ceilings refuse with
/// [`CheckpointError::LimitExceeded`]: `file` with [`TransferBound::Bytes`],
/// checked before the file is allocated; `provider` with
/// [`TransferBound::Payload`]; and text decoded from the graph past
/// `transfer.payload` with [`TransferBound::Payload`], before it is
/// copied. Capture and reconstruction quotas refuse with
/// [`CheckpointError::Transfer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointLimits {
    /// Capture and reconstruction quotas. Decoding for restore charges one
    /// work unit per file byte and per graph byte against `transfer.run`.
    pub transfer: TransferLimits,
    /// Bytes in the whole file, header and digest included.
    pub file: usize,
    /// Bytes in the caller's provider section.
    pub provider: usize,
}

/// Why a checkpoint was not saved, inspected or decoded.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckpointError {
    /// The bytes do not start with the `.fipec` magic; `.fipes` and
    /// `.fipei` files included.
    WrongKind,
    /// Another major or minor version, schema, build or graph codec.
    Version,
    /// The framing is not canonical at byte `offset`: a truncated field,
    /// a trailing byte, a nonzero flag or reserved field, a wrong total or
    /// count, a section out of order, or a list this version never writes.
    Malformed { offset: usize },
    /// Section 6 is not the SHA-256 of the bytes before it.
    Integrity,
    /// The bytes are not the ones the seal was minted over.
    Unsealed,
    /// Another producer's code, or a definition its producer withdrew or
    /// regenerated since.
    Stale,
    /// A capture or reconstruction refusal.
    Transfer(TransferError),
    /// A container ceiling of [`CheckpointLimits`].
    LimitExceeded { bound: TransferBound },
}

/// Proof that this process's encoder wrote exactly some checkpoint bytes,
/// for the producer that checked their code. It cannot be made from bytes,
/// a digest or a path.
#[derive(Clone)]
pub struct Seal {
    /// SHA-256 of the whole file, section 6 included.
    digest: [u8; 32],
    len: usize,
    producer: Weak<Producer>,
}

/// A saved checkpoint: its bytes and the seal minted over them.
pub struct Checkpoint {
    bytes: Vec<u8>,
    seal: Seal,
}
impl Checkpoint {
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    #[must_use]
    pub const fn seal(&self) -> &Seal {
        &self.seal
    }
}

/// A checkpoint whose framing, counts and digest are valid. Nothing in it
/// was decoded or authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointView<'a> {
    build: &'a str,
    graph_abi: &'a str,
    graph: &'a [u8],
    provider: &'a [u8],
}
impl<'a> CheckpointView<'a> {
    /// The major and minor version.
    #[must_use]
    pub const fn version(&self) -> (u16, u16) {
        (1, 0)
    }
    /// The build that wrote it, which is this build.
    #[must_use]
    pub const fn build(&self) -> &'a str {
        self.build
    }
    /// The codec of the graph section.
    #[must_use]
    pub const fn graph_abi(&self) -> &'a str {
        self.graph_abi
    }
    /// Bytes in the graph section.
    #[must_use]
    pub const fn graph_len(&self) -> usize {
        self.graph.len()
    }
    /// The provider bytes the saver supplied.
    #[must_use]
    pub const fn provider(&self) -> &'a [u8] {
        self.provider
    }
    /// Always true: a valid digest names no origin.
    #[must_use]
    pub const fn unverified_origin(&self) -> bool {
        true
    }
}

#[cfg(test)]
impl<'a> CheckpointView<'a> {
    pub(super) const fn graph(&self) -> &'a [u8] {
        self.graph
    }
}

fn graph_abi() -> String {
    alloc::format!("transfer/{}", cache::codec::FORMAT)
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest.finish()
}

/// A transfer refusal as a checkpoint refusal.
pub(super) const fn refusal(error: TransferError) -> CheckpointError {
    match error {
        TransferError::Run(RunError::StaleContext { .. }) => {
            CheckpointError::Stale
        }
        error => CheckpointError::Transfer(error),
    }
}

impl<H, R> CheckedMachine<'_, H, R> {
    /// Save this idle machine's whole environment and `provider` as a
    /// `.fipec` file, sealed for restore in this process.
    ///
    /// # Errors
    ///
    /// [`CheckpointError::LimitExceeded`] for `provider` or the file, or
    /// a graph too deep for the codec; `Stale` for a definition withdrawn
    /// or regenerated; otherwise the capture's refusal.
    pub fn save_checkpoint(
        &self,
        provider: &[u8],
        limits: CheckpointLimits,
    ) -> Result<Checkpoint, CheckpointError> {
        let too_large = |bound| CheckpointError::LimitExceeded { bound };
        if provider.len() > limits.provider {
            return Err(too_large(TransferBound::Payload));
        }
        let capture = self.capture(limits.transfer).map_err(refusal)?;
        let graph = capture
            .encode()
            .ok_or_else(|| too_large(TransferBound::Depth))?;
        let build = cache::sha256::hex(&cache::build());
        let abi = graph_abi();
        let texts = [SCHEMA.as_bytes(), &build, abi.as_bytes(), b""];
        let blob = |bytes: &[u8]| {
            u32::try_from(bytes.len())
                .map_err(|_| too_large(TransferBound::Bytes))
        };
        let (graph_len, provider_len) = (blob(&graph)?, blob(provider)?);
        let payloads = [
            texts.iter().map(|text| 4 + text.len()).sum::<usize>()
                + 4 * EMPTY[0],
            4 * EMPTY[1],
            4 + graph.len(),
            4 * EMPTY[2],
            4 + provider.len(),
        ];
        let total = payloads
            .iter()
            .try_fold(HEADER + 6 * SECTION + 32, |total, payload| {
                total.checked_add(*payload)
            })
            .filter(|total| *total <= limits.file)
            .ok_or_else(|| too_large(TransferBound::Bytes))?;

        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&1_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&(total as u64).to_le_bytes());
        out.extend_from_slice(&6_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        let section = |out: &mut Vec<u8>, tag: u16, payload: usize| {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&1_u16.to_le_bytes());
            out.extend_from_slice(&0_u32.to_le_bytes());
            out.extend_from_slice(&(payload as u64).to_le_bytes());
        };
        let empty = |out: &mut Vec<u8>, lists: usize| {
            out.resize(out.len() + 4 * lists, 0);
        };
        section(&mut out, 1, payloads[0]);
        for text in texts {
            out.extend_from_slice(&blob(text)?.to_le_bytes());
            out.extend_from_slice(text);
        }
        empty(&mut out, EMPTY[0]);
        section(&mut out, 2, payloads[1]);
        empty(&mut out, EMPTY[1]);
        section(&mut out, 3, payloads[2]);
        out.extend_from_slice(&graph_len.to_le_bytes());
        out.extend_from_slice(&graph);
        drop(graph);
        section(&mut out, 4, payloads[3]);
        empty(&mut out, EMPTY[2]);
        section(&mut out, 5, payloads[4]);
        out.extend_from_slice(&provider_len.to_le_bytes());
        out.extend_from_slice(provider);
        let covered = digest(&out);
        section(&mut out, DIGEST, 32);
        out.extend_from_slice(&covered);
        debug_assert_eq!(out.len(), total);
        let seal = Seal {
            digest: digest(&out),
            len: out.len(),
            producer: capture.producer().clone(),
        };
        Ok(Checkpoint { bytes: out, seal })
    }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "restore_checkpoint builds on it")
)]
impl Capture {
    /// Decode sealed checkpoint bytes for restore: they must be exactly the
    /// bytes `seal` was minted over, a valid `.fipec`, and a graph that
    /// decodes within `limits`. The capture is bound to the seal's
    /// producer.
    pub(super) fn open(
        bytes: &[u8],
        seal: &Seal,
        limits: CheckpointLimits,
    ) -> Result<Self, CheckpointError> {
        if bytes.len() != seal.len {
            return Err(CheckpointError::Unsealed);
        }
        let mut meter = Meter::new(limits.transfer).map_err(refusal)?;
        meter.work(bytes.len()).map_err(refusal)?;
        if digest(bytes) != seal.digest {
            return Err(CheckpointError::Unsealed);
        }
        let view = inspect(bytes, limits)?;
        Self::decode(view.graph, seal.producer.clone(), &mut meter).map_err(
            |error| match error {
                TransferError::LimitExceeded { bound, .. } => {
                    CheckpointError::LimitExceeded { bound }
                }
                error => refusal(error),
            },
        )
    }
}

/// Validate `bytes` as a `.fipec` file of this build: framing, counts and
/// digest, without decoding the graph or consulting any Host.
///
/// # Errors
///
/// See [`CheckpointError`]; `file` and `provider` ceilings refuse with
/// `LimitExceeded`.
pub fn inspect(
    bytes: &[u8],
    limits: CheckpointLimits,
) -> Result<CheckpointView<'_>, CheckpointError> {
    if bytes.len() > limits.file {
        return Err(CheckpointError::LimitExceeded {
            bound: TransferBound::Bytes,
        });
    }
    if !bytes.starts_with(MAGIC) {
        return Err(if MAGIC.starts_with(bytes) {
            CheckpointError::Malformed { offset: 0 }
        } else {
            CheckpointError::WrongKind
        });
    }
    let mut input = Cursor {
        bytes,
        at: MAGIC.len(),
        end: bytes.len(),
    };
    if (input.u16()?, input.u16()?) != (1, 0) {
        return Err(CheckpointError::Version);
    }
    input.zero()?;
    let total = input.u64()?;
    let count = input.u32()?;
    input.zero()?;
    if usize::try_from(total).ok() != Some(bytes.len()) {
        return Err(CheckpointError::Malformed { offset: 16 });
    }

    let mut payloads = [0..0, 0..0, 0..0, 0..0, 0..0];
    for (tag, payload) in (1..).zip(&mut payloads) {
        let at = input.at;
        let (found, flags, range) = input.section()?;
        if (found, flags) != (tag, 1) {
            return Err(CheckpointError::Malformed { offset: at });
        }
        *payload = range;
    }
    let mut last = EXTENSIONS - 1;
    let mut extensions = 0_u32;
    let (digest_at, covered) = loop {
        let at = input.at;
        let malformed = CheckpointError::Malformed { offset: at };
        match input.section()? {
            (DIGEST, 1, covered) if covered.len() == 32 => {
                break (at, &bytes[covered]);
            }
            (tag, 0, _) if tag > last => {
                last = tag;
                extensions += 1;
            }
            _ => return Err(malformed),
        }
    };
    input.finish()?;
    if extensions.checked_add(6) != Some(count) {
        return Err(CheckpointError::Malformed { offset: 24 });
    }
    if digest(&bytes[..digest_at]) != covered {
        return Err(CheckpointError::Integrity);
    }

    let [identity, empty2, graph, empty4, provider] =
        payloads.map(|range| Cursor {
            bytes,
            at: range.start,
            end: range.end,
        });
    let (mut identity, mut graph, mut provider) = (identity, graph, provider);
    let schema = identity.text()?;
    let build = identity.text()?;
    let abi = identity.text()?;
    identity.text()?;
    for (mut section, lists) in
        [identity, empty2, empty4].into_iter().zip(EMPTY)
    {
        for _ in 0..lists {
            section.zero()?;
        }
        section.finish()?;
    }
    if schema != SCHEMA
        || build.as_bytes() != cache::sha256::hex(&cache::build())
        || abi != graph_abi()
    {
        return Err(CheckpointError::Version);
    }
    let graph_bytes = graph.blob()?;
    graph.finish()?;
    let provider_bytes = provider.blob()?;
    if provider_bytes.len() > limits.provider {
        return Err(CheckpointError::LimitExceeded {
            bound: TransferBound::Payload,
        });
    }
    provider.finish()?;
    Ok(CheckpointView {
        build,
        graph_abi: abi,
        graph: graph_bytes,
        provider: provider_bytes,
    })
}

/// A cursor over `bytes[at..end]` that reports absolute offsets.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    end: usize,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], CheckpointError> {
        let end = self
            .at
            .checked_add(length)
            .filter(|end| *end <= self.end)
            .ok_or(CheckpointError::Malformed { offset: self.at })?;
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], CheckpointError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }
    fn u16(&mut self) -> Result<u16, CheckpointError> {
        self.array().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Result<u32, CheckpointError> {
        self.array().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Result<u64, CheckpointError> {
        self.array().map(u64::from_le_bytes)
    }
    /// A reserved field, flag word or list count that must be zero.
    fn zero(&mut self) -> Result<(), CheckpointError> {
        let at = self.at;
        match self.u32()? {
            0 => Ok(()),
            _ => Err(CheckpointError::Malformed { offset: at }),
        }
    }
    fn size(&mut self) -> Result<usize, CheckpointError> {
        let at = self.at;
        usize::try_from(self.u64()?)
            .map_err(|_| CheckpointError::Malformed { offset: at })
    }
    /// A section header and where its payload lies: tag, flags, payload.
    fn section(&mut self) -> Result<(u16, u16, Range<usize>), CheckpointError> {
        let tag = self.u16()?;
        let flags = self.u16()?;
        self.zero()?;
        let length = self.size()?;
        let start = self.at;
        self.take(length)?;
        Ok((tag, flags, start..self.at))
    }
    fn blob(&mut self) -> Result<&'a [u8], CheckpointError> {
        let length = self.u32()? as usize;
        self.take(length)
    }
    fn text(&mut self) -> Result<&'a str, CheckpointError> {
        let at = self.at + 4;
        core::str::from_utf8(self.blob()?).map_err(|error| {
            CheckpointError::Malformed {
                offset: at + error.valid_up_to(),
            }
        })
    }
    const fn finish(&self) -> Result<(), CheckpointError> {
        if self.at == self.end {
            Ok(())
        } else {
            Err(CheckpointError::Malformed { offset: self.at })
        }
    }
}
