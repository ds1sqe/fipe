catalogue! {
    AMBIGUOUS_CALL: "WRN001", "warning.ambiguous-call", Usage,
        "Spacing changes how this call supplies its arguments.",
        "With a space, f (a, b) passes one tuple. With no space, f(a, b) \
         passes two arguments. Both readings pass a preliminary parameter \
         check, but the other reading may fail type checking.",
        "Make the intended grouping explicit. Write f a b for two positional \
         arguments or f ((a, b)) for one tuple. Recheck the argument types, \
         required claims and result type after the change.";
}
