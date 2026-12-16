catalogue! {
    WRONG_KIND: "ART001", "artifact.wrong-kind", Refused,
        "The input has a different file header.",
        "The first eight bytes of a binary .fipei interface must be \
         the five letters FIPEI followed by NUL, CR and LF.",
        "Check which file the caller supplied. Give the reader the \
         complete .fipei file. The editor's .fipi files contain plain \
         declaration text.";

    VERSION: "ART002", "artifact.version", Refused,
        "The interface uses an unsupported format version.",
        "The .fipei reader expects major version 1 and minor version 0. \
         These fields describe the layout of the file.",
        "Use a reader for the file's version or have the producer \
         write the interface in version 1.0 format.";

    ENCODING: "ART003", "artifact.encoding", Refused,
        "The interface header specifies an unsupported text encoding.",
        "Version 1.0 requires encoding 1 for UTF-8. The reader checks \
         this field before reading any text.",
        "Have the producer write all text as UTF-8, count its bytes \
         and set the encoding field at byte 24 to 1.";

    FLAGS: "ART004", "artifact.flags", Corrupt,
        "The interface flags or the reserved field contain a nonzero byte.",
        "Version 1.0 requires zero in both the flags at byte 12 and \
         the reserved field at byte 28.",
        "Check both four-byte fields. Have the producer write a \
         version 1.0 file with all eight of those bytes set to zero.";

    LENGTH: "ART005", "artifact.length", Corrupt,
        "The interface has too few or too many bytes for its declared layout.",
        "The total must match the file size, including a 32-byte header \
         and a 32-byte tail. Every field and counted list must fit its \
         frame. Each record must end at its last field. The tail must \
         follow the export list immediately.",
        "Check for a short read. Verify the total at byte 16 and the \
         lengths of texts and records in bytes. Count records and \
         dependency indices in elements. With their length prefixes, \
         records need at least 53 bytes per source, 49 per member and \
         12 per export. Each dependency index adds 4 bytes.";

    UTF8: "ART006", "artifact.utf8", Corrupt,
        "Interface text is invalid UTF-8 or a name contains NUL.",
        "All text must be UTF-8. The package, source and member names \
         and export paths must also be free of NUL. Declaration text \
         may contain NUL.",
        "Check the bytes at the reported offset. Encode the whole \
         text as UTF-8 and update its byte length. Choose names and \
         paths without NUL.";

    ORDER: "ART007", "artifact.order", Corrupt,
        "Interface records or dependency indices are out of order or repeated.",
        "Sources must increase strictly by (origin, name), members by \
         (source index, original start, original end, kind, name) and \
         exports by path. Compare names and paths by UTF-8 bytes. Each \
         member's dependency indices must also increase strictly.",
        "Sort each list by its full key and resolve duplicate keys. \
         Update indices to refer to the same sources and members after \
         sorting. List each dependency once in increasing index order.";

    REFERENCE: "ART008", "artifact.reference", Corrupt,
        "An interface tag, revision or reference is invalid.",
        "Source origins range from 0 through 3 and member kinds from \
         0 through 5. Package and source revisions must be nonzero. \
         A member names a source, and dependencies and exports name \
         members. An export cannot name a contract dependency (kind 5).",
        "Check the tag, revision or index at the reported byte. Count \
         indices from zero and keep each below its table's count. \
         Point each export at the public member it names.";

    SPAN: "ART009", "artifact.span", Corrupt,
        "A member has an invalid byte range.",
        "Every start must be at or before its end. This is the only \
         range check on the original span. Declaration, signature and \
         documentation ranges must start and end on UTF-8 boundaries \
         in the source's stored declaration text. The signature must \
         lie within the declaration. Only a contract dependency may \
         have an empty signature. Empty documentation must use 0..0.",
        "Check the range at the reported byte. Count original offsets \
         in the original source and the other offsets in the stored \
         text, in bytes. Recalculate these ranges after any text edit.";

    TAIL_MISMATCH: "ART010", "artifact.tail-mismatch", Corrupt,
        "The interface tail does not match the preceding bytes.",
        "The reader computes the expected 32-byte tail from every \
         preceding byte, including the header. It does not compare \
         source records with the original files.",
        "Obtain a complete copy of the intended .fipei file or \
         regenerate it from the same sources. Write the tail after \
         finalizing the header and all records.";

    LIMIT: "ART011", "artifact.limit", Limit,
        "The interface exceeds a reader limit.",
        "ArtifactLimits caps the file size, counts of sources, members \
         and exports, bytes per name or path, declaration bytes per \
         source and in total, total dependency indices and table bytes. \
         The tables count the size of each source, member and export \
         descriptor plus 4 bytes per dependency. Each 32-bit length \
         or count and each running total must fit in usize.",
        "Check the recorded sizes first. A text length or record count \
         can exceed its limit before the reader checks whether the \
         data fits. For a larger valid file, raise the relevant ceiling \
         if the size fits, or have the producer write a smaller interface.";
}
