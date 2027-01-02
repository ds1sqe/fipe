catalogue! {
    INVALID_STATE: "ADM001", "admission.invalid-state", Usage,
        "The operation does not fit the current checking request.",
        "A checked session accepts a file reply only while waiting for a \
         file. The check_source helper handles file requests only.",
        "Inspect the outcome of line, query or the previous reply. For a \
         file request, call CheckedSession::reply once with Reply::File and \
         the requested text or None. Keep host calls in the execution phase.";

    INVALID_TICKET: "ADM002", "admission.invalid-ticket", Usage,
        "The ticket or checkpoint does not fit the session.",
        "CheckedSession::withdraw can undo only the latest accepted line \
         in that session. A ticket from another session or an earlier \
         revision cannot identify it. CheckedSession::go_back takes only a \
         checkpoint of the same session.",
        "Keep the ticket from the latest accepted report with its session. \
         Pass that ticket to withdraw once, before accepting another line. \
         Keep a checkpoint with the session it was taken of.";

    INVALID_SOURCE: "ADM003", "admission.invalid-source", Refused,
        "The source cannot be prepared for execution.",
        "Preparation needs a consistent set of modules and checked code. \
         A failed source check or a file stem that duplicates a selected \
         prepared module can prevent it from producing an executable.",
        "Check the source with the same declarations and imports. Inspect \
         the first diagnostic in the session report. If supplying prepared \
         modules, check the bindings and remove duplicate file sources.";

    PREPARATION_LIMIT: "ADM004", "admission.preparation-limit", Limit,
        "Preparing the program exceeds a producer limit.",
        "Preparation charges source, checked tables and generated code \
         against limits on nodes, edges, members and work. A large literal \
         can exhaust the node allowance before execution.",
        "Check the reported bound. Reduce repeated generated source or \
         supply large constant data as equivalent input where possible. \
         Embedders can raise that bound in ProducerLimits within budget.";

    REVISION_EXHAUSTED: "ADM005", "admission.revision-exhausted", Limit,
        "The producer has run out of revision numbers.",
        "Publishing or withdrawing code advances a finite revision counter. \
         Reusing an old number could make stale code appear current.",
        "Create a fresh checked session and check the required sources \
         again. Use its new executables and tickets. Account for any \
         earlier effects before running code again.";

    DEFECT: "ADM006", "admission.defect", Defect,
        "Checked code has lost its producer's published declarations.",
        "Every executable keeps its producer alive. The producer must have \
         a current catalogue even after a line is withdrawn.",
        "Report this as a Fipe bug. Include the version, error detail and \
         a minimal sequence of checks, withdrawals, transfers and runs \
         that reproduces it.";

    STALE_CONTEXT: "ADM007", "admission.stale-context", Usage,
        "The code or retained value no longer fits the source context.",
        "A run needs definitions from the same producer and creation \
         generations. A withdrawal can invalidate a reference even if a \
         later declaration reuses the name or index.",
        "Check the affected source again in the current session. Use the \
         new executable and recreate dependent values in that context.";

    INVALID_CONTRACT: "ADM008", "admission.invalid-contract", Refused,
        "Admission cannot match a call to its checked contract.",
        "The call site, parameter types and selected implementation must \
         agree. For example, the runtime expects map to take a callback \
         even if a custom prelude declares a number in its place.",
        "Compare the declarations with the runtime's bundled prelude, \
         including callback types and arities. Restore the matching \
         contract and recheck the program. If it already matches, report \
         the call site and Fipe version.";

    INVALID_REFERENCE: "ADM009", "admission.invalid-reference", Refused,
        "The run refers to code or data outside its checked context.",
        "Every reference must resolve in the admitted program. An imported \
         root carries only its reachable dependencies. A later callback \
         can require a global that the transfer omitted.",
        "Check callbacks in inputs and replies against the receiving \
         context. Run on the original machine or export a root that \
         includes the required callback and its dependencies.";

    INPUT_ARITY: "ADM010", "admission.input-arity", Refused,
        "The number of open spots does not match the host input.",
        "An entry can take at most one input value. A script ending in \
         a b => a leaves two spots open. For a retained root, one open \
         spot requires a value and zero requires no input.",
        "Bind known arguments first. If several fields come from the host, \
         decode them from one input in the program. For an executable \
         returning data, use run (or begin for a stepped run). For a retained \
         root, pass Some(value) to run_root for one open spot or None for \
         data.";

    INPUT_MISMATCH: "ADM011", "admission.input-mismatch", Refused,
        "The supplied input does not fit the parameter type.",
        "Admission checks the shape of the input value against the open \
         parameter before applying it. For example, text containing digits \
         is still text when the parameter expects an integer. A NaN or an \
         infinity fits no type.",
        "Check the parameter and decode the input into the corresponding \
         Fipe value before calling begin_with_input. For a String \
         parameter, pass Value::text with the intended text.";

    INVALID_INPUT_REFERENCE: "ADM012", "admission.invalid-input-reference", Refused,
        "Admission cannot validate a reference in a supplied value.",
        "A matching outer type is insufficient. A closure must refer to \
         valid code and captures, and a resource must belong to the \
         expected context. A handle from another session can fail this check.",
        "Obtain the value in the receiving session. Check nested callbacks \
         and handles too. Use a checked transfer for portable values and \
         acquire resources from the intended owner.";

    VALUE_PROOF: "ADM013", "admission.value-proof", Refused,
        "Admission cannot establish the type or origin of an internal value.",
        "The checker can accept a program whose value flow admission cannot \
         verify. For example, folding a collection of functions into a \
         callback can obscure which code the result invokes.",
        "Trace how the value is built and used. If possible, express the \
         same computation with explicit calls in the same order. If the \
         refusal persists, report a small reproducer with the location.";

    MISSING_MEMBER: "ADM014", "admission.missing-member", Refused,
        "The host has no offer for a required member.",
        "Each reachable host call needs a matching declaration and a bound \
         handler. A declaration alone does not implement the call.",
        "Select a host that provides the required module and member. If \
         embedding Fipe, check the full module path and register an Offer \
         for the matching checked declaration.";

    INCOMPATIBLE_HOST_DECLARATION: "ADM015", "admission.incompatible-interface", Refused,
        "The host member does not uniquely match the required contract.",
        "The name is present, but admission needs exactly one matching \
         declaration with the required availability. Types, ranges and \
         refinements can distinguish otherwise similar signatures. The \
         code keeps an earlier word: it says interface for what is now \
         a declaration.",
        "Compare the program's declaration and its dependencies with the \
         host's checked declarations. Use a host implementing that exact \
         contract and rebuild its offers from the matching declarations.";

    MISSING_INTRINSIC: "ADM016", "admission.missing-intrinsic", Refused,
        "The runtime lacks a required prelude implementation.",
        "An intrinsic needs both a matching runtime declaration and a \
         native implementation. Adding a declaration such as a new show \
         member to a custom prelude does not install runtime code for it.",
        "Use the prelude bundled with the runtime. For a new operation, \
         provide a Fipe implementation or declare and implement it through \
         a host module, then check the source again.";

    INCOMPATIBLE_INTRINSIC: "ADM017", "admission.incompatible-intrinsic", Refused,
        "The runtime rejects a prelude operation's name or signature.",
        "Native lookup must recognize the operation by name and its \
         declaration must match the runtime contract. A new name such as \
         quux has no native operation. A known name such as sqrt can have \
         the wrong result type, for example String instead of F64.",
        "For a known operation, restore its signature from \
         decl::prelude_source(). For a new name, remove the unsupported \
         prelude declaration and define the operation with a Fipe body \
         if needed. Then recheck the program.";

    UNSUPPORTED_TRANSPORT: "ADM018", "admission.unsupported-transport", Refused,
        "The handler cannot carry the call's arguments or result.",
        "A handler's transport must support every value crossing the call. \
         A scalar transport cannot carry a vector. Generic positions may \
         need checking again at dispatch.",
        "In a script or REPL, select a host that can carry the values. \
         Changing a declaration alone cannot change the transport. When \
         building a host, register a handler that accepts the actual \
         values, for example with Transport::Value for a vector.";

    INCOMPLETE: "ADM019", "admission.incomplete", Refused,
        "Admission cannot follow every call the run might make.",
        "Admission must account for every reachable host call. Some \
         indirect calls, including show on a user-defined generic type, \
         can leave a path unproved even when the program type checks.",
        "Make the target explicit where the implementation is known. For \
         example, put the rendering logic in showB, use it in the Show \
         implementation of B, and call showB (B 1) directly at that site. \
         Known limits in Documentation/runtime-admission.md names other \
         refused forms. If no equivalent rewrite is clear, report the \
         example.";

    INVALID_OFFER: "ADM020", "admission.invalid-profile", Usage,
        "An offer does not identify the expected host declaration.",
        "Offers::new checks the selector and full contract against its \
         checked declarations. A selector from another set can refer to \
         a different member or have no match. The code keeps an earlier \
         word: it says profile for what is now an offer.",
        "Select the external host or commands member with declaration on \
         the checked declarations passed to Offers::new. Build the offer \
         with that member, including its original ranges and refinements.";

    DUPLICATE_OFFER: "ADM021", "admission.duplicate-entry", Usage,
        "Two offers use the same selector.",
        "Offers::new accepts at most one handler per checked declaration. \
         Changing the transport or handler does not change the selector. \
         The code keeps an earlier word: it says entry for what is now an \
         offer.",
        "Check each Offer::selector before assembling the list. Register \
         one handler per selector and route any alternatives inside it.";

    INVALID_CALL: "ADM022", "admission.invalid-call", Usage,
        "The operation does not match the machine's current state.",
        "Dispatch requires a pending call and a reply requires its live \
         dispatched identity. External calls, retained results and roots \
         must also match the installed program and owning machine.",
        "Check the last stop. Dispatch a requested call once and reply \
         with its CallId. For external calls use the admitted site and \
         result type. Retain a live successful result and use its root \
         only on its owner.";

    ALREADY_DISPATCHED: "ADM023", "admission.already-dispatched", Usage,
        "The pending call has already been dispatched.",
        "A handler can have effects. The machine invokes it at most once \
         for a given request, even when a later reply is refused.",
        "Keep the CallId from the first dispatch and answer that call. \
         If a reply was refused before acceptance, correct the reply \
         without invoking the handler again.";

    INVALID_REPLY: "ADM024", "admission.invalid-reply", Usage,
        "The host reply does not fit the pending call.",
        "A host call takes a value reply. Its result must satisfy the \
         expected shape, resource ownership and transport restrictions. \
         A NaN or an infinity fits no type. A file reply belongs to a file \
         request.",
        "Check the call's result type. In a DAP replay, correct the \
         recorded reply and launch again. In Rust, if the call is still \
         pending, send the corrected Reply::Value with the same CallId \
         without repeating the handler's effects.";

    INVALID_WITHDRAWAL: "ADM025", "admission.invalid-withdrawal", Usage,
        "The withdrawal does not apply to this machine.",
        "The machine must have joined the line from the same producer \
         and still be at a revision covered by the withdrawal.",
        "Pass the CheckedWithdrawal returned by that session to each \
         machine still using the line, once per machine, before installing \
         later revisions.";

    RUN_PAUSED: "ADM026", "admission.run-paused", Usage,
        "The machine still has a run or result in progress.",
        "Withdrawal and snapshot operations need an idle machine. A run \
         may still use the code, and even a completed run can have a \
         terminal result waiting to be consumed.",
        "Handle pending requests and drive the run to completion. Consume \
         any queued terminal result with next_stop before retrying the \
         operation.";

    RUN_LIMIT: "ADM027", "admission.run-limit", Limit,
        "An admission operation exceeds its work or graph limit.",
        "Admission counts nodes, edges, members and work when proving a \
         run, checking offers or transferring state. These limits are \
         independent of VM fuel.",
        "In a script, compare it with the programs under Known limits in \
         Documentation/runtime-admission.md, which also names forms that \
         run. Within budget, embedders can raise the reported bound in RunLimits \
         for admission, OfferLimits for offers or TransferLimits.run \
         for export or import.";

    INVALID_DECLARATION: "ADM028", "admission.invalid-declaration", Usage,
        "The declarations do not form a valid checked contract.",
        "Declarations must resolve in context and match their source \
         metadata. File stems must be nonempty and unique. Ordinary files \
         cannot declare resources and must obey parameter and field rules. \
         A reported module index is local to the group and load order \
         used by this check. It does not identify a file across tools.",
        "Give each file a distinct, nonempty stem. Check the declarations \
         in the order supplied to this check. Use the byte range when \
         present to look for unknown types, missing imports, invalid \
         signatures or conflicting parameter names. Keep resource \
         declarations in the host.";

    MISSING_DECLARATION: "ADM029", "admission.missing-declaration", Refused,
        "The target declarations lack a required member.",
        "Compatibility compares the selected member's full identity. A \
         member of the same name in a different module or on a different \
         owner does not match.",
        "Look up the selected index in the required declarations. Supply \
         the corresponding module, owner and member in the target, then \
         check compatibility again.";

    INCOMPATIBLE_DECLARATION: "ADM030", "admission.incompatible-declaration", Refused,
        "The target lacks a unique compatible declaration for this member.",
        "The member identity exists, but exactly one target must match \
         the full source contract and provide the required availability. \
         Types and referenced contract definitions count in the comparison.",
        "Compare both checked signatures, including their dependencies, \
         limits and availability. Supply a single matching declaration \
         in the target and repeat the comparison.";

    INVALID_MEMBER: "ADM031", "admission.invalid-member", Usage,
        "The selected index is outside the required declarations.",
        "The indices passed to compatible address the required set. \
         Indices are local to one checked set and start at zero.",
        "Select the index from required.members().iter().enumerate() \
         and pass it to target.compatible with that same required set.";

    DECLARATION_LIMIT: "ADM032", "admission.declaration-limit", Limit,
        "Checking or comparing declarations exceeds a limit.",
        "Declaration checks count modules, members, nodes and work, \
         including dependencies of selected signatures. They can also \
         charge a shared preparation or admission budget.",
        "Check the reported bound and the set of modules and members \
         supplied. Omit unused inputs where safe or increase the relevant \
         declaration or shared limit within the host's budget.";

    INVALID_PACKET: "ADM033", "admission.invalid-packet", Refused,
        "The snapshot does not meet the transfer contract.",
        "A transfer requires a consistent graph from the same build. \
         Values must have valid representations, including finite floats \
         and canonical large integers.",
        "Check the values selected for export. Create a fresh packet with \
         CheckedMachine::export and import it in the same build. Report a \
         reproducible rejection of a valid, unchanged packet.";

    AFFINITY: "ADM034", "admission.affinity", Refused,
        "The selected state contains a resource tied to its owner.",
        "A live resource cannot move to another machine in a snapshot. \
         A retained root can reach one indirectly through a capture or \
         global.",
        "Keep resource operations on the owning machine. Transfer only \
         portable data, or have the destination acquire its own resource \
         when the host permits that operation.";

    TRANSFER_LIMIT: "ADM035", "admission.transfer-limit", Limit,
        "The snapshot exceeds a transfer quota.",
        "TransferLimits bounds packet bytes, decoded payload, allocations, \
         depth and retained roots separately from run limits.",
        "Check the exhausted bound. Select a smaller equivalent set of \
         roots or adjust that transfer quota within budget. After a failed \
         import, recover the packet with ImportFailure::into_parts.";

    READER: "ADM036", "admission.reader", Io,
        "The host could not read the program input.",
        "A reader can reject the type of the open spot or fail to read or \
         decode the input. The command reads text or bytes. It recognizes \
         byte input by the lowered vector type, so Vec<Integer> also \
         receives bytes.",
        "Check the reader's error. In a script, take a String and parse it \
         before calling your function, for example with read<Integer> and \
         a case for invalid input. Embedders can supply a reader for the \
         required type. Restore consumed input before retrying.";

    HANDLER_TYPE: "ADM037", "admission.handler-type", Usage,
        "A Rust function was offered whose types are not the declared ones.",
        "Offer::function compares the function's argument and result types \
         with the declaration it is offered for. A type with a limit, such \
         as U8, counts as the type below it.",
        "Compare the two types in the message. Change the function or the \
         declaration so that they agree, or use Offer::new for a type that \
         has no Rust type here.";
}
