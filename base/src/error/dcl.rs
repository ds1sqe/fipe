catalogue! {
    MODULE_NAME: "DCL001", "decl.module-name", Name,
        "The host module name is invalid.",
        "A host module path must be a single dotted name. Each segment must \
         start with a lowercase letter. The roots prelude and commands are \
         reserved.",
        "Register the module under a name such as text.open and use that \
         path in imports. Check for empty segments and stray spaces.";

    MODULE_CONFLICT: "DCL002", "decl.module-conflict", Name,
        "A host submodule and a value have the same name.",
        "Each segment after the first denotes a member of the parent module. \
         If a declares a value b, the path a.b cannot also name a module, \
         even as a parent of a.b.c.",
        "Give the value or the submodule a distinct name in the parent. \
         Update its registration, references and imports together.";

    SPOTS: "DCL003", "decl.spots", Type,
        "A declaration breaks a parameter, field or receiver rule.",
        "Names in one parameter or field list must be unique. Bool flags \
         need distinct initials for their short forms. In a supplied member \
         signature, self must come last.",
        "Give each spot a distinct name. For flags such as long and links, \
         try long and followLinks. Put other parameters before self and \
         update the handler and callers to match the signature.";

    CLAIM_BLOCK: "DCL004", "decl.claim-block", Type,
        "A declaration does not satisfy a claim.",
        "A claim needs a known target and member limit. A shaped type must \
         list the claim. Each required member must be supplied or derived \
         with the required type. Extra or repeated members are invalid.",
        "Compare the type header and impl with the limit. Supply missing \
         members in one claim block, check their signatures and bodies, \
         and avoid repeating them in a plain impl. For Zero, check zero.";

    UNKNOWN_DOC_SPOT: "DCL005", "decl.unknown-doc-spot", Usage,
        "Declaration documentation cannot identify a parameter.",
        "A parameter entry needs a name from the declared signature. An arm \
         header must identify one parameter by name or guide depth.",
        "Match the entry to the label, for example x for (x: U64). In an \
         arm header, use an unambiguous parameter name or count the leading \
         | marks from zero for the first parameter.";

    NOT_DECLARATION: "DCL006", "decl.not-declaration", Syntax,
        "A host declaration file contains a non-declaration line.",
        "A top-level line outside an item must bind a single name. A bare \
         expression or a destructuring pattern cannot declare that name.",
        "Write a signature such as size: String -> Integer for a host \
         function or a binding such as count = 1 for a named value. Put \
         executable script lines in the program.";

    RESOURCE_FORM: "DCL007", "decl.resource-form", Type,
        "A resource declaration must be opaque and supplied by the host.",
        "A resource denotes a host-managed reference. Only host modules and \
         commands can declare one, without a base, members or limits.",
        "Declare the handle as type resource Handle in the host declarations. \
         Keep its representation in the host and declare the operations \
         that take or return it separately.";

    DUPLICATE: "DCL008", "decl.duplicate", Name,
        "A name is declared twice in one namespace.",
        "Within a declaration namespace, type names must be unique and value \
         names must be unique. A signature and a separate binding both \
         declare a value.",
        "Compare both sites. Keep one copy of a repeated declaration. For \
         an annotated binding, write count: Integer = 1 on one line. Give \
         distinct items distinct names and update their uses.";

    CONSTRUCTOR_COLLISION: "DCL009", "decl.constructor-collision", Name,
        "Two types declare the same constructor.",
        "Constructors share a namespace even for private types. A record \
         also introduces its own type name as a constructor.",
        "Choose distinct constructor names, for example LeftEnd and RightEnd \
         instead of two constructors called End. Update construction sites \
         and patterns for the corresponding type.";

    NOT_YET_CHECKED: "DCL010", "decl.not-yet-checked", Syntax,
        "A declaration uses an unsupported literal prefix or suffix.",
        "The parser accepts affixed literals in expressions and patterns. \
         The declaration checker currently handles only the byte string \
         prefix b on an ordinary quoted string without a suffix.",
        "For bytes write b\"abc\". If milliseconds constructs the intended \
         duration, replace 10ms in an expression with milliseconds 10. In \
         a pattern, bind the value and use a guard, for example \
         n if n == (milliseconds 10) => 1.";
}
