catalogue! {
    INPUT: "ANA001", "analysis.input", Usage,
        "The analysis source map does not match the supplied sources.",
        "Each source index must name a text. Origins and file names must \
         be unique within their lists. Origin::This uses the current \
         index. An import of current_file uses the current text without \
         needing a mapping. If mapped, its text must agree. Map each \
         remaining file and any other origin used in a location. Spans \
         must fit the text and start and end on UTF-8 character boundaries.",
        "Use the exact texts that produced the modules and declarations. \
         Check current, current_file and each origin mapping, including \
         sources of related locations. In the editor, check for a file \
         with the same stem as the document but different text.";

    SOURCE_LIMIT: "ANA002", "analysis.source-limit", Limit,
        "One source exceeds the analysis byte limit.",
        "When max_source_bytes is set, each text in Sources must fit \
         that many UTF-8 bytes. The source index starts at zero.",
        "Check the indicated text in Sources.texts. Supply the intended \
         revision and set max_source_bytes to at least its byte length.";

    TOTAL_LIMIT: "ANA003", "analysis.total-limit", Limit,
        "The analysis sources together are too large.",
        "The sum of the UTF-8 byte lengths of all supplied texts must fit \
         in usize, even without a limit. When max_total_bytes is set, the \
         sum must also be at most that limit.",
        "Count each text in Sources.texts, including repeated texts. \
         Omit unused copies and update the source indices. If the total \
         fits in usize, set max_total_bytes high enough for that total.";

    SOURCE_COUNT_LIMIT: "ANA004", "analysis.source-count-limit", Limit,
        "Too many sources were supplied for analysis.",
        "When max_sources is set, the number of entries in Sources.texts \
         must be at most that limit. Empty and repeated texts count too.",
        "Keep the texts needed for the snapshot and update the source \
         indices. Set max_sources to at least the resulting text count.";
}
