catalogue! {
    BUDGET: "RUN001", "run.budget", Limit,
        "The run exhausted its budget.",
        "The next operation needs more work or storage than the remaining \
         allowance covers. A large input or unbounded recursion can \
         exhaust the budget even before the program produces output.",
        "Check that each recursive call approaches a base case. If the work \
         is bounded, reduce the input or raise the exhausted limit. For \
         example, fipe run main.fipe --budget 1000000 allows a million units.";

    DIVIDE_BY_ZERO: "RUN002", "run.divide-by-zero", Fault,
        "Integer division or remainder has a zero divisor.",
        "The divisor must be nonzero for both the quotient and the \
         remainder. For example, (1).div 0 has no integer result.",
        "Trace the divisor back to its source. If zero is a valid input, \
         handle that case before dividing, for example by reporting an \
         empty sample before computing an average.";

    NOT_FINITE: "RUN003", "run.not-finite", Fault,
        "A floating-point value is infinite or NaN.",
        "F32 and F64 values must be finite. A caller can supply a \
         non-finite value, or an operation can produce one through \
         overflow, division by zero or an argument outside its domain.",
        "Check the value at its source. If a caller supplied it, check \
         that it is finite before passing it to Fipe. For 1.0 / d, handle \
         d == 0.0 first. Check intermediate results for overflow too.";

    NOT_EXACT: "RUN004", "run.not-exact", Fault,
        "The exact numeric conversion could not be completed.",
        "The conversion must preserve the value. An Integer cannot hold \
         a fractional part, and F32 or F64 can lose significant bits. \
         When converting a literal to Integer, Fipe stops if the decimal \
         point must move more than 4096 places in either direction, even \
         before it can tell whether the number is whole.",
        "Check the target type and the spelling of the number. Keep 2.5 \
         as F64 if the fraction matters. For a large decimal shift, use \
         an equivalent spelling with a smaller shift. For example, write \
         0 instead of 0e4097.";

    REFUTED: "RUN005", "run.refuted", Fault,
        "A value failed a required test at run time.",
        "The program tried to use a value where a limit must hold. The \
         test rejected it. For example, the divisor in n / d must be nonzero.",
        "Compare the reported value with the condition on the receiving \
         type or operation. Handle inputs that fail the condition before \
         passing them on, such as d == 0 before n / d.";

    CAST: "RUN006", "run.cast", Fault,
        "A required conversion rejected its input.",
        "A reader could not interpret the input or the value failed a \
         condition of the target type. For example, 300 is outside the \
         range of U8.",
        "Check the input format and target range. If rejection is expected, \
         use read for text or try<U8> for a checked conversion to U8 and \
         handle both Ok and Err.";

    DEFECT: "RUN007", "run.defect", Defect,
        "The run reached a state the engine did not expect.",
        "For example, execution reached a block the compiler excluded. \
         This can indicate a defect in Fipe. It can also happen when a \
         host supplies a value whose contents differ from its declared \
         type in a part the engine does not check, such as the result \
         of a returned function.",
        "If you embed Fipe, compare the handler's reply with the declared \
         type, including nested values and function results. Consider \
         fipe::admit::CheckedMachine for more checks before the first \
         effect. Otherwise, or if the reply agrees, report the smallest \
         example with its inputs, the fault detail and the Fipe version.";

    HOST: "RUN008", "run.host", Refused,
        "A host operation failed or the run refused host data.",
        "A host call failed, or Fipe could not accept a host input, \
         declaration or reply. A host can return an empty message. For \
         a public value operation the caller is the host.",
        "For a missing file, check the path and working directory. Compare \
         inputs and replies with their declared types. If the detail is \
         empty, inspect the host call, its arguments and the handler's \
         reply. For a value operation, use the value and tables from the \
         same checked unit.";

    MESSAGE: "RUN009", "run.message", Fault,
        "The program or a built-in operation raised a fault.",
        "The program called fault with a message, or an operation has no \
         result for its input. The detail gives the message from that site.",
        "Find the call at the reported location and trace its arguments. \
         For example, if head received an empty sequence, handle the \
         empty case before taking the first element.";

    INPUT_ARITY: "RUN010", "run.input-arity", Usage,
        "Host input requires exactly one open spot on the last line.",
        "Input enters the function on the last top-level line. A binding \
         or a non-function leaves no spot, and a function with several \
         open spots cannot take the input in one application.",
        "Supply any extra arguments so only the input spot remains. \
         For text input with fipe run, define f: String -> String = x => x \
         and put f on its own last line. For binary input, use a Vec<U8> \
         spot.";

    RESOURCE_NOT_FOUND: "RUN011", "run.resource.not-found", Usage,
        "The checked tables contain no resource type with that name.",
        "ResourceType::registered looks up the exact namespace and name \
         in one set of checked tables. An unused declaration may have no \
         entry there.",
        "Check both names and use the tables of the unit that uses the \
         type. A type declared in the entry is found with \
         ResourceType::registered_in_entry, not registered. If the type \
         only occurs in a host result, obtain its witness while that call \
         is pending.";

    RESOURCE_AMBIGUOUS: "RUN012", "run.resource.ambiguous", Usage,
        "Several checked types match the resource lookup.",
        "ResourceType::registered needs one meaning for the namespace and \
         name. Matching text alone cannot distinguish multiple identities.",
        "Use the tables from the intended checked unit and check for \
         repeated declarations under the same namespace. For a pending \
         call, use its result witness to select the exact identity.";

    NOT_RESOURCE: "RUN013", "run.resource.not-resource", Usage,
        "The named type is not a resource.",
        "ResourceType::registered found the type, but its declaration \
         does not mark it as a resource. An ordinary record cannot serve \
         as an opaque host reference.",
        "Check the namespace and type name against the host declarations. \
         Look up the declared resource itself, such as Handle in \
         pub type resource Handle, instead of a record containing it.";

    NOT_MONOMORPHIC: "RUN014", "run.resource.not-monomorphic", Usage,
        "The resource type requires type arguments.",
        "ResourceType::registered accepts only types without parameters. \
         A name such as Rd does not identify which instance of Rd<T> \
         a reply must carry.",
        "Use pending_resource_type for a direct resource result or \
         pending_resource_type_at for a nested one. These obtain the \
         instance with the type arguments fixed by that call.";

    NO_PENDING_CALL: "RUN015", "run.resource.no-pending-call", Usage,
        "There is no pending host call to supply a result type.",
        "The machine keeps the expected result only while it waits for \
         the host to answer a call.",
        "Query the machine that yielded Request::Call after receiving \
         the request and before replying or abandoning the run.";

    NOT_RESOURCE_RESULT: "RUN016", "run.resource.not-resource-result", Usage,
        "The selected result does not yield a resource witness.",
        "The whole result or the selected part must itself be a resource. \
         A composite needs a path to the resource. Some results, including \
         zero-length arrays, cannot expose one at all.",
        "Inspect the declared result type. For a resource in the first \
         tuple position, use pending_resource_type_at with \
         &[ResourceStep::Tuple(0)]. For ordinary data, return the data \
         without requesting a resource witness.";

    NON_CONCRETE: "RUN017", "run.resource.non-concrete", Usage,
        "The resource identity cannot be determined completely.",
        "A witness needs the exact checked type and its arguments. The \
         pending call lacks information needed to establish that identity.",
        "Check the host declaration and how the call fixes its type \
         parameters. For example, a result Rd<T> needs a concrete T at \
         the call. Never substitute a witness from another checked unit.";

    INVALID_PATH: "RUN018", "run.resource.invalid-path", Usage,
        "A resource path step does not fit the result type.",
        "Each step selects a part of the type reached so far. The reported \
         step is zero-based. Its kind or index is invalid there.",
        "Follow the declared result from the root up to that step. Check \
         the constructor and field indices. Use ResourceStep::Element \
         for a sequence element type, without a value index.";

    RESOURCE_BUDGET: "RUN019", "run.resource.budget", Limit,
        "A resource type lookup ran out of work units.",
        "Looking up the type of a host call's result can require work \
         to follow a path and resolve the selected type. The ordinary \
         VM charges the run. A lookup on HostCall uses the allowance \
         for dispatch, including when an external engine makes the call.",
        "Check the result path and allow enough work for the lookup. \
         On the ordinary VM, stop work on the pending call and \
         send the normal reply to observe the budget fault, or abandon \
         the run. For a lookup on HostCall, handle the error directly \
         and check the work limit for dispatch.";
}
