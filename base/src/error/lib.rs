catalogue! {
    INVALID_NAME: "LIB001", "library.invalid-name", Name,
        "A library source has an invalid module name.",
        "Each source needs one Fipe name, even when no root selects it. \
         Each part between dots must start with a lowercase ASCII letter \
         and contain only ASCII letters, digits and underscores. \
         The roots prelude, commands and self are reserved.",
        "Use a name such as shapes.point. Check for spaces, empty parts \
         and keywords used alone. Update roots, dependencies, bindings \
         and imports that refer to the source.";

    DUPLICATE: "LIB002", "library.duplicate", Name,
        "Two library sources have the same name.",
        "A module name must identify one source in the entire list, \
         including sources outside the selected roots.",
        "Keep one copy of a repeated source. If two sets of sources \
         both supply std, choose one facade or combine their exports \
         and dependencies in a single std source.";

    MISSING: "LIB003", "library.missing", Name,
        "A required library source is missing.",
        "The library needs a source for each root and for every declared \
         dependency and direct source import of a selected module.",
        "Check the spelling and supply the missing source. For use \
         self.point in shapes, supply shapes.point and list it as a \
         dependency. Omit host modules from source dependency lists.";

    CYCLE: "LIB004", "library.cycle", Name,
        "The library dependencies form a cycle.",
        "Following the declared dependencies of a selected source leads \
         back to a module already on the same path.",
        "Remove any extra dependencies and self-imports. If two modules \
         need each other's definitions, move the shared definitions into \
         a third module and update both imports and dependency lists.";

    COLLISION: "LIB005", "library.collision", Name,
        "A selected library source has the name of a host module.",
        "The host declarations already supply a module under this name. \
         A selected source cannot replace it.",
        "Give the source a distinct name and update references to it. \
         To use the host module alone, import it and omit it from the \
         source roots and dependency lists.";

    MODULE_LIMIT: "LIB006", "library.module-limit", Limit,
        "The selected library has too many modules.",
        "Limits.modules counts each source selected by the roots and \
         their dependencies once. This count is checked before parsing.",
        "Count the distinct sources required by the roots. Select only \
         the roots you need or raise Limits.modules to cover that count.";

    SOURCE_BYTE_LIMIT: "LIB007", "library.source-byte-limit", Limit,
        "The selected library exceeds its byte limit.",
        "Limits.source_bytes counts the UTF-8 bytes of each selected \
         source text once, plus the owner, local name and target of \
         every binding for those owners. The total must fit in usize.",
        "Count bytes, including the binding names. Omit unused roots \
         or bindings, or raise Limits.source_bytes to cover the total \
         if it fits.";

    DEPENDENCIES: "LIB008", "library.dependencies", Refused,
        "The declared dependencies differ from the source imports.",
        "A source must list each distinct direct source import once, \
         using the module name after resolving aliases, bindings and \
         self imports. Host modules are separate.",
        "Compare the two lists. Keep the intended imports in the text \
         and list their full source names once each in dependencies. \
         For use self.point in shapes, list shapes.point.";

    BINDING_INVALID_NAME: "LIB009", "library.binding.invalid-name", Name,
        "A library binding contains an invalid name.",
        "The owner and target must be valid library names. The local \
         name must follow the same rules and have just one part. \
         Each part starts with a lowercase letter. The roots prelude, \
         commands and self are reserved.",
        "Check all three names. For example, to let shapes.draw import \
         shapes.point as point, use owner shapes.draw, local name point \
         and target shapes.point.";

    BINDING_DUPLICATE: "LIB010", "library.binding.duplicate", Name,
        "A local name is bound twice for the same owner.",
        "An owner can have only one binding for each local name, even \
         if both rows name the same target or the owner is unselected.",
        "Keep one binding for a repeated target. To import two distinct \
         targets in one owner, give them different local names and \
         update that owner's imports.";

    BINDING_MISSING_OWNER: "LIB011", "library.binding.missing-owner", Name,
        "A library binding names a missing owner.",
        "The owner is the source whose imports use this binding. It \
         must appear in the supplied sources even when no root selects it.",
        "Check the owner's full module name. Supply that source or \
         remove the binding if the owner is no longer part of the library.";

    BINDING_MISSING_TARGET: "LIB012", "library.binding.missing-target", Name,
        "A library binding names a missing target.",
        "The target must name a supplied source, even when no root \
         selects the owner. A binding alone does not select the target.",
        "Check the target's full module name and supply that source. \
         If the owner imports it, list the target's full name in the \
         owner's dependencies.";

    BINDING_COLLISION: "LIB013", "library.binding.collision", Name,
        "A local binding name is already in use.",
        "For a selected owner, a local name cannot name a host module, \
         a prelude or command value, or a supplied source other than \
         the target.",
        "Choose an unused local name and update the owner's imports \
         and references to it. Keep the full target name in the binding \
         and in the dependencies for that import.";
}
