catalogue! {
    BUDGET: "CHK001", "check.budget", Limit,
        "A required evaluation exhausted its compile budget.",
        "The checker has a finite allowance for each evaluation. A demanded \
         compile-time value or test must finish within that allowance.",
        "Check recursion for a reachable base case and reduce the work or \
         input size. If the result can wait until execution, remove the \
         Compile demand.";

    DIVIDE_BY_ZERO: "CHK002", "check.divide-by-zero", Check,
        "Compile-time integer division has a zero divisor.",
        "Integer division and remainder both require a nonzero divisor. The \
         checker encountered zero while evaluating the expression.",
        "Check the divisor before using / or %. For example, if zero should \
         yield zero, write if d == 0 { 0 } else { n / d }.";

    NOT_FINITE: "CHK003", "check.not-finite", Check,
        "A compile-time floating-point result is not finite.",
        "F32 and F64 cannot hold infinity or NaN. Overflow, division by zero \
         or an operation outside its domain can produce such a result.",
        "Check the operands before evaluating the operation. Guard against a \
         zero divisor or rescale large operands to keep intermediate results \
         finite.";

    NOT_EXACT: "CHK004", "check.not-exact", Check,
        "A computed number cannot enter the target type exactly.",
        "Numeric conversion must preserve the value. An integer cannot hold \
         a fractional part and a float can lose precision when the value \
         needs too many significant bits.",
        "Keep the value in its original type or choose a target that holds \
         it exactly. For example, keep 1.5 as F64 or explicitly round it \
         before conversion to Integer.";

    REFUTED: "CHK005", "check.refuted", Check,
        "A compile-time check rejected the value.",
        "A limit test ran on the indicated value and returned False. The \
         value cannot enter the place that requires that limit.",
        "Inspect the named limit's condition and change the value to satisfy \
         it. For a test of self > 0, supply 1 instead of 0.";

    CAST: "CHK006", "check.cast", Check,
        "A required cast failed during compile-time evaluation.",
        "The conversion rejected its input. For example, a reader may reject \
         the text or a value may fail the target type's test.",
        "Supply an accepted value, as in n: I64 = \"42\". For fallible \
         input, call read or try<T> and handle the result. For example, if \
         zero is a suitable fallback, replace to<U8> x with try<U8> x || 0.";

    UNREACHABLE: "CHK007", "check.unreachable", Defect,
        "Compile-time evaluation reached an unexpected state.",
        "For example, the evaluator may reach a block the compiler \
         excluded. This can indicate a defect in Fipe. A host can also \
         supply a value whose contents differ from its declared type \
         in a part the engine does not check.",
        "If you embed Fipe, compare what the handler returned with its \
         declared type, including function results. For host runs, \
         fipe::admit::CheckedMachine checks more before the first effect. \
         Otherwise, or if the value agrees, report the smallest example, \
         its imports, the diagnostic and the Fipe version.";

    HOST: "CHK008", "check.host", Check,
        "Compile-time evaluation encountered a host fault.",
        "The evaluator could not prepare or complete the operation. \
         Compile-time expressions must be pure and cannot request host \
         services. The accompanying detail identifies the failure.",
        "Move host calls out of the compile-time expression and pass in \
         known data. If preparation fails on pure input, report the detail \
         with a minimal example.";

    MESSAGE: "CHK009", "check.message", Check,
        "Compile-time evaluation stopped with a fault message.",
        "The evaluated code raised a fault. The accompanying message \
         describes the condition, which may come from an explicit fault in a \
         function or test.",
        "Find the operation that produced the message and correct its \
         inputs. Guard a call to fault by handling the exceptional case \
         before the call.";

    MISSING_OWNER: "CHK010", "check.missing-owner", Name,
        "The checker cannot find the file that owns the fragment.",
        "A file fragment uses the private bindings of an existing module. \
         The checker looks it up by its full stem among the supplied files.",
        "Pass the original file module under its full stem, including any \
         parent names, and use that stem in Context::File. For the entry \
         script use Context::Entry.";

    FRAGMENT_BOUNDARY: "CHK011", "check.fragment-boundary", Usage,
        "The fragment starts inside a top-level item or expression.",
        "Context::Entry uses a byte offset in the combined module to tell \
         earlier setup apart from the fragment. A single entry cannot \
         belong to both parts.",
        "Finish the original entry, add a blank line and append the \
         fragment. Parse that combined source and set fragment_start to \
         the number of bytes before the fragment, including the separator.";
}
