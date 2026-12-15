catalogue! {
    UNKNOWN_PARAMETER: "DOC001", "doc.unknown-parameter", Usage,
        "Documentation names an unknown parameter.",
        "A named header must identify a parameter of its arm. A definition \
         entry uses the signature's parameter labels when present. A binding \
         inside a destructured argument does not name the whole argument.",
        "Check the spelling against the label or arm pattern. For an unnamed \
         pattern, put the description beside the complete pattern.";

    AMBIGUOUS_PARAMETER: "DOC002", "doc.ambiguous-parameter", Usage,
        "The documented name does not identify one parameter consistently.",
        "A name must identify exactly one slot in the documented arm. A \
         shared entry must identify the same slot in every arm.",
        "Rename repeated parameters within an arm. For shared docs, use the \
         declared label or a consistent name in the same position across \
         arms, or document each arm separately.";

    MISSING_PARAMETER: "DOC003", "doc.missing-parameter", Usage,
        "A documentation guide points past the last parameter.",
        "In an unnamed staircase, each leading | advances one parameter from \
         the first. The arm's patterns determine the count, including \
         parameters with defaults.",
        "Remove excess guides. Use ## First for the first parameter and ## | \
         Second only if the arm has a second parameter.";

    DUPLICATE_PARAMETER: "DOC004", "doc.duplicate-parameter", Usage,
        "Parameter documentation repeats a target or an unresolved name.",
        "Two descriptions select the same slot or repeat a name that cannot \
         be resolved uniquely. A shared entry covers the corresponding slot \
         in each matching arm.",
        "Check the name in each arm. Correct unknown names and merge \
         descriptions of one slot. If the name refers to different slots, \
         document each in its own arm header.";

    DECREASING_DEPTH: "DOC005", "doc.decreasing-depth", Usage,
        "Documentation guide depth decreases within an arm.",
        "An unnamed staircase follows parameter order. Repeating a depth \
         continues the same description. You can skip slots, including ones \
         documented elsewhere.",
        "Move shallower rows before deeper rows. For example, put ## First \
         above ## | Second.";
}
