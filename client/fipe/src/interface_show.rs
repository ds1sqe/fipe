//! `fipe interface --show FILE`: the plain text view of a `.fipei` file.
//! It reads the file's bytes through `InterfaceArtifact::parse` and
//! nothing else: no profile, no library, no source.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    interface::{read, refusal},
    output::stdout,
    Ran,
};
use fipe_base::artifact::{
    ArtifactLimits, Export, InterfaceArtifact, MemberKind, Source, SourceOrigin,
};
use fipe_semantic::decl::visible;
use std::{fmt::Write as _, ops::Range, path::Path};

/// Print the view of `file`: exit 0, or the entry of the cause and exit
/// 1 for bytes that are not an interface file.
pub fn show(file: &Path) -> Ran {
    let limits = ArtifactLimits::default();
    let bytes = read(file, limits)?;
    let artifact = match InterfaceArtifact::parse(&bytes, limits) {
        Ok(artifact) => artifact,
        Err(error) => return Ok(refusal(file, error.diagnostic())),
    };
    stdout(format_args!("{}", head(&artifact)));
    // One export at a time: the output is not built whole, since many
    // exports may name one large declaration.
    for export in artifact.exports() {
        stdout(format_args!("\n{}", entry(&artifact, export)));
    }
    Ok(0)
}

/// The package line and one line per source.
fn head(artifact: &InterfaceArtifact<'_>) -> String {
    let mut text = format!(
        "package {} revision {}\n",
        visible(artifact.package()),
        artifact.revision()
    );
    for source in artifact.sources() {
        let _ = writeln!(text, "{}", source_line(source));
    }
    text
}

fn source_line(source: &Source<'_>) -> String {
    let mut digest = String::new();
    for byte in source.digest {
        let _ = write!(digest, "{byte:02x}");
    }
    format!(
        "source {} {} revision {} digest {digest}",
        origin(source.origin),
        visible(source.name),
        source.revision
    )
}

const fn origin(origin: SourceOrigin) -> &'static str {
    match origin {
        SourceOrigin::Prelude => "prelude",
        SourceOrigin::Commands => "commands",
        SourceOrigin::Host => "host",
        SourceOrigin::File => "file",
    }
}

const fn kind(kind: MemberKind) -> &'static str {
    match kind {
        MemberKind::Value => "value",
        MemberKind::Type => "type",
        MemberKind::ResourceType => "resource-type",
        MemberKind::Constructor => "constructor",
        MemberKind::Method => "method",
        MemberKind::ContractDependency => "contract-dependency",
    }
}

/// One export: label lines start at column 0 and text from the file is
/// always indented, so no line of the file can read as a label.
fn entry(artifact: &InterfaceArtifact<'_>, export: &Export<'_>) -> String {
    let mut text = format!("export {}\n", visible(export.path));
    let member = usize::try_from(export.member)
        .ok()
        .and_then(|index| artifact.members().get(index));
    let Some(member) = member else {
        return text;
    };
    let _ = writeln!(text, "kind {}", kind(member.kind));
    if member.name != export.path {
        let _ = writeln!(text, "original {}", visible(member.name));
    }
    let source = usize::try_from(member.source)
        .ok()
        .and_then(|index| artifact.sources().get(index));
    if let Some(source) = source {
        block(&mut text, "docs", source, &member.docs);
        block(&mut text, "declaration", source, &member.declaration);
    }
    text
}

/// A label and, when the span holds text, its lines indented by four.
fn block(
    text: &mut String,
    label: &str,
    source: &Source<'_>,
    range: &Range<u32>,
) {
    let part = usize::try_from(range.start)
        .ok()
        .zip(usize::try_from(range.end).ok())
        .and_then(|(start, end)| source.declarations.get(start..end));
    let Some(part) = part.filter(|part| !part.is_empty()) else {
        return;
    };
    let _ = writeln!(text, "{label}");
    // A newline stays one; every other control character is escaped.
    for line in part.split_terminator('\n') {
        let _ = writeln!(text, "    {}", visible(line));
    }
}
