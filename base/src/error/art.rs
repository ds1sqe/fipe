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

    PACKAGE: "ART012", "artifact.package", Refused,
        "The package name cannot name an interface.",
        "A package name is the first text of a .fipei file. It must not \
         be empty and must not contain NUL. A name longer than the \
         ceiling is reported as a limit, not as this refusal.",
        "Pass a nonempty package name without NUL. Give the same name \
         to each write of one package so later writes can follow the \
         earlier interface.";

    EXPORT: "ART013", "artifact.export", Refused,
        "An export path is repeated or does not name one public member.",
        "Each path is a module name, a dot and then a name or Type.member. \
         The module is the longest prefix that names a library source, a \
         host module or commands. The path must be well formed, listed \
         once and public, and must name a declared member, directly or \
         through a public use. A private helper is not an export.",
        "Count the paths from zero and check the one reported. Spell the \
         module and the member as the source declares them. Remove a \
         repeated path. Make the member public or leave it out.";

    UNRETAINED: "ART014", "artifact.unretained", Refused,
        "A source does not match the text kept for it.",
        "The writer parses the text kept for each library source, \
         declaration module and the prelude, and compares the result \
         with the parsed module it holds. The text is empty after a \
         transfer restore, in a checking copy or in a namespace built \
         from its default. A parsed module changed after parsing also \
         differs from its text. A namespace whose tables of declared names \
         differ from its module, a library source with no parsed module \
         and a prelude other than the shipped one are refused too, and so \
         is a source whose name holds a NUL.",
        "Build the sources and declarations from their text, with the \
         library preparation and the declaration parsers, and do not \
         change their fields afterwards. Write the interface from the \
         owner that parsed the text.";

    LINEAGE: "ART015", "artifact.lineage", Refused,
        "The earlier interface belongs to another package.",
        "Revisions come only from the earlier interface of the same \
         package. An interface of another package gives no revision to \
         continue.",
        "Pass the earlier interface of this package, or none for a \
         first write. Check that the package name is the one the \
         earlier file records.";

    EXHAUSTED: "ART016", "artifact.exhausted", Refused,
        "The package revision cannot advance.",
        "A changed or new source takes the package revision after the \
         earlier one. The earlier revision is already the largest \
         64-bit number, so no later revision exists. Revision 0 is \
         never written.",
        "Start a new package name, or write with no earlier interface \
         if the lineage may restart.";

    OUTPUT_LIMIT: "ART017", "artifact.output-limit", Limit,
        "The interface to write exceeds a ceiling.",
        "The writer charges the output against ArtifactLimits before it \
         grows: file size, counts of sources, members and exports, bytes \
         per name or path, declaration bytes per source and in total, \
         dependency indices and table bytes. A source longer than \
         4,294,967,295 bytes cannot have its spans written either.",
        "Raise the ceiling the reader will use, export fewer paths or \
         split the package. Divide a source longer than 4,294,967,295 \
         bytes.";

    PAIR_PACKAGE: "ART018", "artifact.pair-package", Refused,
        "The interface belongs to another package.",
        "Pairing compares the package name the interface file records \
         with the name the caller gives, before it reads anything \
         else. The two are equal byte for byte or the file is not the \
         interface of that package.",
        "Pair the file with the package that wrote it, or give the \
         name the file records. Write the interface again for this \
         package if the name is the one that changed.";

    PAIR_REVISION: "ART019", "artifact.pair-revision", Refused,
        "The interface has another revision than the one asked for.",
        "Pairing compares the package revision the interface file \
         records with the revision the caller expects, after the \
         package name and before the sources. A revision of the same \
         package is a label, so a file of another revision is not the \
         one the caller was given.",
        "Pass the revision of the file that was published with the \
         package, or fetch the file of the revision asked for.";

    PAIR_SOURCE: "ART020", "artifact.pair-source", Refused,
        "A source of the interface differs from the owner's.",
        "A source record is refused when its revision is 0 or above \
         the package revision, which the owner never writes. Pairing \
         then writes the interface again from the owner, with the \
         export paths of the file and the file as the earlier \
         interface, and compares each record. A source differs in its \
         digest or its declaration text, or the owner has a source the \
         file lacks or lacks one it lists. The index counts the \
         file's sources from zero. Pairing proves the content and that \
         the revisions are possible, not the history: with package \
         revision 3 a source at 1, 2 or 3 pairs.",
        "Write the interface again from the owner's sources and \
         publish it with the package. Check that the file belongs to \
         these sources and not to an earlier or a later edit.";

    PAIR_MEMBER: "ART021", "artifact.pair-member", Refused,
        "A member of the interface differs from the owner's.",
        "Every source matches, but a member differs in its name, \
         kind, spans, dependencies or the source it belongs to, or \
         the owner has a member the file lacks or lacks one it \
         lists. The owner writes its members again from the same \
         sources, so the file was not written by this checker from \
         them. The index counts the file's members from zero.",
        "Write the interface again from the owner's sources and \
         publish it with the package. Do not edit the records or \
         the declaration text of a file by hand.";

    PAIR_EXPORT: "ART022", "artifact.pair-export", Refused,
        "An export of the interface differs from the owner's.",
        "A path of the file no longer names a public member of the \
         owner, or names another member than the file records. The \
         paths are checked before any record is compared, so a source \
         may differ as well. A changed public use or a removed export \
         gives this refusal. The index counts the file's exports from \
         zero. Exports the owner has beyond the file do not matter.",
        "Restore the public member or the public use the path names, \
         or write the interface again and publish it with the \
         package.";
}
