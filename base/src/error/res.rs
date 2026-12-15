catalogue! {
    DEFAULT_SCOPE: "RES001", "resolve.default-scope", Name,
        "A default refers to a local outside its scope.",
        "A default may use module-level names and earlier parameters or \
         fields. It cannot capture a local from an enclosing function or \
         block.",
        "Make the local an earlier parameter. For example, define f = v (x = \
         v) => x and call f v.";

    SELF_DEFAULT: "RES002", "resolve.self-default", Name,
        "A default refers to its own binding.",
        "The binding being declared is unavailable to its own parameter \
         defaults, even when the function body can call itself.",
        "Use an independent value or helper in the default, as in f = (n = \
         1) => n. Put recursive calls in the body.";

    UNKNOWN_NAME: "RES003", "resolve.unknown-name", Name,
        "No value with this name is in scope.",
        "The name must resolve at this use. Ordinary line bindings and \
         imports become visible in source order, and a local binding stays in \
         its scope.",
        "Check spelling and case. Define the value before use or pass it as \
         a parameter. For an exported value, write use shapes.area and refer \
         to area, or write use shapes and refer to shapes.area.";

    UNKNOWN_NAME_IN: "RES004", "resolve.unknown-name-in", Name,
        "An imported module exports this unqualified name.",
        "Importing a module binds its local name or alias. Its exported \
         values still need that prefix or a separate import.",
        "After use shapes, write shapes.area. After use shapes as s, write \
         s.area. To refer to area directly, import it with use shapes.area.";

    NO_GATE: "RES005", "resolve.no-gate", Type,
        "The type name cannot be used as a value here.",
        "A type name alone does not provide a constructor or a gate. A gate \
         checks a value against a limited type's test.",
        "Use a type annotation such as x: Integer = 1. If Point claims \
         From<Integer>, write 1 | to<Point> to convert an integer.";

    TIMING_FORM: "RES006", "resolve.timing-form", Syntax,
        "A timing form needs exactly one operand.",
        "Compile and Init specify when an expression must be ready. They \
         cannot stand alone, act as first-class functions, receive a pipe or \
         serve as patterns.",
        "Apply the timing name directly to one expression, as in x = Compile \
         (1 + 2). Group a call or pipeline inside the parentheses.";

    UNKNOWN_TYPE: "RES007", "resolve.unknown-type", Name,
        "The named type is not in scope.",
        "Types have their own namespace. A value binding with the same \
         spelling does not introduce a type.",
        "Check the type's spelling and case, declare it with type, or import \
         it. For example, use shapes.Point brings the exported type Point \
         into scope.";

    CASE_RULE: "RES008", "resolve.case-rule", Name,
        "The first character of a name has the wrong case for its role.",
        "Type and constructor names start with A-Z. Bindings, fields, \
         parameters and ordinary members start with a lowercase ASCII letter \
         or an underscore. Use the same rule for an alias as for the imported \
         name.",
        "Rename the declaration or alias and its uses consistently. For \
         example, write type P { x: Integer } and p = P 1, or use shapes as s \
         for a module.";

    DUPLICATE: "RES009", "resolve.duplicate", Name,
        "A name is defined twice where it must be unique.",
        "Two declarations occupy the same name in a context that requires \
         one definition, such as the fields of a record.",
        "Compare the two declaration sites. Remove the duplicate, rename one \
         definition and its uses, or alias one of the imports.";

    DECLARATION_FORM: "RES010", "resolve.declaration-form", Syntax,
        "A declaration-only form appears in program source.",
        "Scripts need definitions for signatures and impl members. Labeled \
         parameter types, opaque types and resource declarations belong in \
         host declarations.",
        "Supply any missing body. Move parameter names and defaults from the \
         function type into the arm, as in f: Integer -> Integer = x => x. \
         Register host-only declarations with the host.";

    SELF_OUTSIDE_BODY: "RES011", "resolve.self-outside-body", Name,
        "Self has no enclosing type here.",
        "Self refers to the enclosing type and can denote its constructor. \
         Outside a type or impl context there is no such enclosing type.",
        "Use the concrete type name, as in p: Point = Point 1, or put the \
         member inside impl Point.";

    UNKNOWN_MODULE: "RES012", "resolve.unknown-module", Name,
        "An import names an unavailable module.",
        "The module path must identify a module supplied by the host or a \
         file available to the module loader.",
        "Check the import path and spelling. For use shapes, make \
         shapes.fipe available to the loader or supply the corresponding host \
         module.";

    NOT_EXPORTED: "RES013", "resolve.not-exported", Name,
        "The import does not select an exported name of the module.",
        "A selective import follows a module path to one public binding. A \
         type in that module cannot serve as another module in the path.",
        "Check the spelling and visibility of the exported binding. For a \
         type's public member, import the type with use shapes.P, then write \
         P.foo.";

    UNKNOWN_MEMBER: "RES014", "resolve.unknown-member", Name,
        "No value or member is accessible under this qualified name.",
        "The selected namespace must make the name available for this use. A \
         module may keep a value private or export only a type with that \
         spelling.",
        "Check the qualifier, spelling and exports. Use a public value or \
         mark the intended export pub in its module. For an instance field, \
         use the value as the receiver, as in p.x.";

    IMPL_OUTSIDE_MODULE: "RES015", "resolve.impl-outside-module", Name,
        "The implementation is outside the type's defining module.",
        "An impl belongs to the module that declares its target type. A \
         local impl for an imported type can pass unused yet leave the member \
         unavailable.",
        "Define the member in the type's own module and mark it pub to call \
         it from another module. If you cannot change that module, write a \
         separate function that accepts the type.";

    LIMITED_IMPL: "RES016", "resolve.limited-impl", Type,
        "A limit cannot own an implementation.",
        "A type that narrows a base uses the base's members. A member limit \
         with no base describes requirements for types that claim it.",
        "For a narrowed type, define the operation on the underlying type in \
         its own module or use a separate function. For type My where \
         Self.foo: Integer, write type P: My { x: Integer } and impl P: My { \
         foo = 2 }.";

    UNKNOWN_FIELD: "RES017", "resolve.unknown-field", Name,
        "The record form names an undeclared field.",
        "A record construction or pattern must use field names from the \
         chosen type or constructor.",
        "Check the field list and constructor. For type Point { x: Integer \
         }, write Point { x: 1 } to set x.";

    PRIVATE_FIELD: "RES018", "resolve.private-field", Name,
        "The checker treats this argument or field as private.",
        "Only public fields are available outside the module. The checker \
         can count separate elements of a public vector as extra constructor \
         arguments.",
        "Check the public fields first. For one vector, keep all elements \
         together, as in Bucket [3, 4]. Omit a private flag or argument only \
         if the default is intended. Otherwise use a public written \
         constructor or factory. In patterns use .. and cover remaining \
         cases.";

    PRIVATE_MEMBER: "RES019", "resolve.private-member", Name,
        "A qualified name refers to a private member.",
        "A public type can have private implementation members. Only the \
         defining module can refer to those members by name.",
        "Use a public member or function. If the member is part of the \
         intended public API, mark it pub inside the defining impl.";

    IMPORT_CYCLE: "RES020", "resolve.import-cycle", Name,
        "The imports form a cycle.",
        "Following use declarations leads back to a module already on the \
         import path. The checker requires an acyclic set of file \
         dependencies.",
        "Remove a self-import or move shared definitions into a third module \
         that both sides can import without a reverse dependency.";

    NO_MAIN: "RES021", "resolve.no-main", Syntax,
        "An imported file contains a top-level expression.",
        "Only the main script can have standalone expression lines at file \
         scope. An imported file allows only items and bindings at that \
         level.",
        "Move the expression to the main script or export a function. For \
         example, put pub calc = _ => 2 + 2 in shapes.fipe and call \
         shapes.calc () after use shapes.";

    NOT_YET_CHECKED: "RES022", "resolve.not-yet-checked", Syntax,
        "A literal uses an unsupported prefix or suffix.",
        "The lexer accepts affixed literals, but the checker handles only \
         supported forms such as byte strings.",
        "Remove the affix and use a type annotation, as in n: I64 = 42. For \
         bytes, use a byte literal such as b\"abc\".";

    NUMERIC_NAME: "RES023", "resolve.numeric-name", Name,
        "A numeric type name starts with a lowercase letter.",
        "Built-in numeric type names are case-sensitive and start with an \
         uppercase letter.",
        "Use the spelling in the diagnostic, for example x: I64 = 1 instead \
         of x: i64 = 1.";
}
