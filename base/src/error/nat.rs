catalogue! {
    SHORT: "NAT001", "native.short", Corrupt,
        "The native bytes end before an item is complete.",
        "A number takes eight bytes. A text, byte field or list needs \
         enough bytes for its declared length or count.",
        "Check the lengths and supply the complete item. Rebuild an \
         incomplete executable from source. For a pipe, use the same \
         Fipe revision at both ends and send the whole encoded message.";

    REPLY_LENGTH: "NAT002", "native.reply-length", Limit,
        "The encoded host reply exceeds 64 MiB.",
        "The limit is 67108864 bytes after the eight-byte length. The \
         encoder checks the result before returning it. The runtime \
         checks the announced length before reading the reply body.",
        "Call encode_reply before writing the length. If the result is \
         too large, split the work across calls with smaller results.";

    TAG: "NAT003", "native.tag", Corrupt,
        "The tag is not valid at this position in the native message.",
        "Each field has its own set of tags. Even a known value tag \
         can be out of place. For example, tag 10 can show a function \
         in a line or final result but cannot supply a reply.",
        "Check field order and encode with Frame::encode or encode_reply. \
         Use the same Fipe revision at both ends. A Done frame carries \
         no version, so a difference may go undetected.";

    MALFORMED: "NAT004", "native.malformed", Corrupt,
        "The data does not fit the native encoding.",
        "Headers, source profiles, text and numbers must fit their formats. \
         Floats must be finite. Value depth is at most 256 and references \
         name completed containers in this message. Envelopes and \
         embedded entry lists must end exactly after their last field.",
        "Check UTF-8, numeric ranges, value depth and reference order. \
         Use the matching encoder and rebuild stored data from source. \
         Keep the tools, runtime and pipe reader on one Fipe revision.";

    OPAQUE: "NAT005", "native.opaque", Refused,
        "This value cannot cross the host pipe in this position.",
        "Resources and type witnesses cannot cross. A function can \
         appear only for display in a main line or result. A packed \
         value needs data. These rules also apply inside containers.",
        "Send plain data that matches the declaration. Apply a function \
         before sending its result or use the in-process host for a \
         supported resource operation.";

    REPEATED_HOST: "NAT006", "native.repeated-host", Name,
        "Two host sources have the same name.",
        "A host source name identifies one declaration text in a unit \
         or envelope. This includes the commands source.",
        "Keep one source per host name. Combine declarations for the \
         same module and put all commands in one commands source. Use \
         distinct UTF-8 file stems in a host directory.";

    REPEATED_FILE: "NAT007", "native.repeated-file", Name,
        "Two file modules have the same name.",
        "A file module name must identify one source within the list \
         of files supplied with the program.",
        "Supply the module once. For distinct modules, give each a \
         distinct stem and update its imports.";

    REPEATED_ENTRY: "NAT008", "native.repeated-entry", Corrupt,
        "Two embedded cache entries have the same name.",
        "The executable carries a list of named byte strings. A name \
         must select just one entry, even if both contents are equal.",
        "Rebuild the executable from source. When assembling its bytes \
         use Recorded and embedded to keep one entry per name.";

    RAW_RESOURCES: "NAT009", "native.raw-resources", Refused,
        "Raw native code generation cannot use resource declarations.",
        "The raw MIR path checks the whole host header, even private \
         and unused declarations. It has no checked transport choice.",
        "Use Unit::new_checked and the resulting executable with \
         NativeInput::with_native_transport. For raw MIR, supply a \
         header without resource declarations.";

    TRANSPORT: "NAT010", "native.transport", Refused,
        "The checked program cannot be prepared for native transport.",
        "Native output needs a program that can be joined within the \
         run limits and a supported route for its values. Open resource \
         positions, missing check information or calls outside the \
         supported data members can prevent this.",
        "Check the indicated byte range. Give inputs, host results and \
         the last expression concrete types. Check the whole script again. \
         For closed resource positions use the checked executable and \
         a matching in-process host. If joining exceeds the limits, \
         reduce the program.";

    MISSING_MAIN: "NAT011", "native.missing-main", Usage,
        "The legacy unit has no program entry.",
        "The first source row is the program entry, whatever its name. \
         The remaining rows describe the host. A unit with no rows has \
         no entry.",
        "Pass the main text to Unit::new_checked, or put the entry row \
         first when assembling a unit.";

    DEFECT: "NAT012", "native.defect", Defect,
        "The native tools reached an inconsistent internal state.",
        "A script check without diagnostics must yield executable code. \
         The runtime may only send a frame on an active host pipe. \
         Dispatch must match the provider member bound in the offer. \
         The linked example's fixed script must return a tuple.",
        "Report the detail with the Fipe revision, build command, \
         sources and steps needed to repeat the result.";

    LEGACY_ENVELOPE: "NAT013", "native.legacy-envelope", Usage,
        "The Legacy source profile cannot build a library envelope.",
        "Only the Standard and None source profiles supply the prepared \
         library that an envelope carries.",
        "For Legacy, pass the host sources and files to Unit::build \
         or Unit::new_checked. Use Envelope for a source profile with a library.";

    FINGERPRINT: "NAT014", "native.fingerprint", Corrupt,
        "The native fingerprints differ.",
        "Rebuilding compares the computed program or envelope fingerprint \
         with the stored number. An envelope includes source text, even \
         comments. After admission the runtime compares the admitted and \
         rebuilt program fingerprints.",
        "Rebuild the executable from matching sources. Use the exact \
         same Fipe revision for the compiler and runtime.";

    PIPE_IO: "NAT015", "native.pipe-io", Io,
        "The runtime could not read or write a complete pipe message.",
        "A host call needs a complete outgoing frame and an incoming \
         length and reply. The final Done frame must also be writable. \
         An incomplete read or write ends the exchange.",
        "Check both pipe ends and the system detail. Read each full \
         frame and send the eight-byte length and entire encoded reply \
         for each call. Close both ends after a transport error.";

    WRITE_ROOTS: "NAT016", "native.write-roots", Io,
        "The native host could not resolve a write directory.",
        "The Legacy host resolves the working directory and every \
         directory in FIPE_ALLOW_WRITE before starting the program.",
        "Check the working directory and each colon-separated path in \
         FIPE_ALLOW_WRITE. Use existing directories the process can reach.";

    PIPE_RESOURCES: "NAT017", "native.pipe-resources", Refused,
        "This program needs resource handling unavailable over the pipe.",
        "A carried program needs the admitted host to issue its \
         resources and account for their use. The host pipe runs without \
         that admission step.",
        "Run with the matching in-process host, or change the host \
         operations to exchange ordinary data over the pipe.";

    DUPLICATE_SYMBOL: "NAT018", "native.duplicate-symbol", Name,
        "The ELF object defines one symbol twice.",
        "Each defined symbol needs its own name across all sections \
         and both local and global definitions.",
        "Keep one definition per symbol. If two definitions are needed, \
         rename one and adjust the relocations that refer to it.";

    CC_INVOKE: "NAT019", "native.cc-invoke", Io,
        "The linker driver cc could not be run or its result collected.",
        "Fipe runs cc from PATH and needs its exit status and output \
         to determine whether linking succeeded.",
        "Check the system detail. Make sure cc is available on PATH \
         and can run and finish in this environment.";

    CC_STATUS: "NAT020", "native.cc-status", Refused,
        "The linker driver cc did not finish successfully.",
        "The driver must link the object, runtime archive and system \
         libraries into the selected output. It may exit without \
         writing a message.",
        "Check any detail from cc, the output path and the system \
         libraries. Use an x86-64 Linux runtime archive built with the \
         exact Fipe revision that produced the object.";

    UNBOUND_LABEL: "NAT021", "native.unbound-label", Name,
        "A jump has no matching label in its function.",
        "Each jump target needs a Bind with the same label number in \
         that function. Labels in other functions do not count.",
        "Check the jump's label number and bind it at the intended \
         destination in this function.";

    REBOUND_LABEL: "NAT022", "native.rebound-label", Name,
        "The assembler found two bindings for one label.",
        "A label number denotes one location within a function. Only \
         one Bind may use it, even at the same offset.",
        "Remove an extra Bind or use a fresh label number for a second \
         destination and update the jumps that should reach it.";

    IR_WRITE: "NAT023", "native.ir-write", Io,
        "The compiler could not prepare or write the LLVM IR file.",
        "Compiling IR needs a temporary path for the .ll file and a \
         complete write before clang can start.",
        "Check the system detail, the object file name and its parent \
         directory. Make room for the temporary directory and IR file.";

    CLANG_INVOKE: "NAT024", "native.clang-invoke", Io,
        "The compiler could not run clang or collect its result.",
        "Fipe needs the selected clang command to start, finish and \
         return its exit status and output.",
        "Check the system detail. Use FIPE_CLANG to name the clang \
         executable or make clang-23 available on PATH. Check that \
         it can run and finish in this environment.";

    CLANG_STATUS: "NAT025", "native.clang-status", Refused,
        "The selected clang command did not finish successfully.",
        "Clang must compile the supplied LLVM IR to a position-independent \
         object. It may exit without writing a message.",
        "Check any detail from clang, the IR, the object path and the \
         selected compiler. Try clang-23. If generated IR is refused, \
         report the source, Fipe revision and compiler version.";

    COMMAND: "NAT026", "native.command", Usage,
        "The native command requires build.",
        "The first argument of fipe-native selects its only command, build.",
        "Start with fipe-native build, then give the source and -o output.";

    OPTION_VALUE: "NAT027", "native.option-value", Usage,
        "A native build option is missing its value.",
        "The -o, --host, --module and --runtime options each take the \
         next argument as a path.",
        "Put the intended path directly after the reported option.";

    OPTION: "NAT028", "native.option", Usage,
        "The native build option is not recognized.",
        "The fipe-native build command accepts only the options in its \
         usage line. Outside an option value, a leading dash starts \
         an option.",
        "Check the option spelling. For a source name beginning with \
         a dash, use a path such as ./-example.fipe.";

    EXTRA_SOURCE: "NAT029", "native.extra-source", Usage,
        "The native build has an extra source argument.",
        "The command takes one main file. Imported modules are supplied \
         separately.",
        "Keep one main source and use --module FILE for each imported \
         file module.";

    SOURCE: "NAT030", "native.source", Usage,
        "The native build needs a main source path.",
        "An argument used as an option value does not also name the \
         program entry.",
        "Give the main file as its own argument, for example \
         fipe-native build main.fipe --object -o main.o.";

    OUTPUT: "NAT031", "native.output", Usage,
        "The native build needs an output path.",
        "The command writes an executable or an object to the file \
         selected with -o.",
        "Supply -o followed by the intended file name. With --object, \
         use the object file name there.";

    HOST_READ: "NAT032", "native.host-read", Io,
        "The native builder could not read the host declarations.",
        "The --host directory and its entries must be readable. Each \
         path ending in .fipe selected by the builder must be readable \
         as UTF-8 text.",
        "Check the directory path and the system detail. Check each \
         .fipe file there and save its declarations as UTF-8.";

    MODULE_STEM: "NAT033", "native.module-stem", Name,
        "Two module paths supply the same module name.",
        "The builder uses the file stem without its directory. When a \
         stem is not UTF-8, replacing unreadable bytes with the same \
         character can give different stems the same name.",
        "Pass the file once. If you need both files, give them distinct \
         UTF-8 stems and update their imports.";

    OBJECT_WRITE: "NAT034", "native.object-write", Io,
        "The native builder could not write the object file.",
        "With --object the output is the object itself. For linking, \
         the builder writes a temporary object for the chosen output.",
        "Check the system detail and output path. Use a writable file \
         location with enough room for the complete object.";

    RUNTIME: "NAT035", "native.runtime", Usage,
        "Linking needs a native runtime archive.",
        "The builder needs either a --runtime path or FIPE_NATIVE_RUNTIME \
         to select the runtime for the executable.",
        "Build fipe-native-runtime with the same Fipe revision and pass \
         --runtime followed by the path to libfipe_native_runtime.a.";

    OBJECT_PATH: "NAT036", "native.object-path", Io,
        "The builder could not prepare a temporary object path.",
        "Linking needs a temporary directory and object name derived \
         from the output file. The parent directory must be usable.",
        "Check the output name and system detail. Choose a file in an \
         existing writable directory. For long paths, check TMPDIR too.";

    PLATFORM: "NAT037", "native.platform", Refused,
        "This host does not support fipe build.",
        "The native and LLVM executable paths of fipe build target \
         x86-64 Linux and require that host for building.",
        "Run fipe build on x86-64 Linux with a runtime archive from \
         the same Fipe revision.";

    ABI_VERSION: "NAT038", "native.abi-version", Refused,
        "The provider uses a different ABI version.",
        "The adapter accepts version 2 of the scalar ABI. The descriptor \
         declares its version before the adapter reads any text.",
        "Build the provider with the matching fipe.h or fipe_ffi::abi \
         definitions. Use FIPE_ABI_VERSION or abi::VERSION.";

    DESCRIPTOR_SIZE: "NAT039", "native.descriptor-size", Refused,
        "The provider descriptor has the wrong size.",
        "The size field must equal the size in bytes of the complete \
         provider descriptor for this target, including padding.",
        "Build both sides for the same target with matching definitions. \
         Set size to sizeof(FipeProvider) in C or size_of::<abi::Provider>() \
         in Rust.";

    CALL_FUNCTION: "NAT040", "native.call-function", Usage,
        "The provider has no call function.",
        "A scalar provider needs a callback to receive requests and emit \
         replies. Provider::new checks for it before reading the module name.",
        "Set the descriptor's call field to a function with the FipeCall \
         signature and keep its code loaded while the provider is in use.";

    REGISTERED_MODULE: "NAT041", "native.registered-module", Name,
        "The provider module is already registered.",
        "Provider::register cannot replace a host module in this set of \
         declarations, even if the declarations are identical.",
        "Register the module once. If the providers serve different \
         modules, give them distinct names and adjust their imports.";

    FILE_REQUEST: "NAT042", "native.file-request", Usage,
        "A provider received a file request.",
        "Provider::call handles Request::Call. A file request asks the \
         driver for the source of a module.",
        "Handle Request::File in the driver and answer with Reply::File. \
         Send only calls for this provider to Provider::call.";

    REPEATED_MEMBER: "NAT043", "native.repeated-member", Name,
        "A member appears twice in the provider selection.",
        "Provider::bind builds one offer per selected member. Each name \
         must occur at most once in the supplied list.",
        "Keep one occurrence of the name. Check for overlap when \
         combining member lists.";

    PROVIDER_MEMBER: "NAT044", "native.provider-member", Name,
        "A name does not select exactly one external provider member.",
        "Provider::bind looks for an external declaration at the top \
         level of this provider's module in the checked declarations. \
         A member on a type or a definition with a body does not count.",
        "Register the module before checking the declarations. Pass the \
         member name alone, such as integer for proof.ops.integer, to \
         the provider for that module.";

    DECLARATION_INDEX: "NAT045", "native.declaration-index", Usage,
        "The call's declaration index is outside the table.",
        "A call identifies a host declaration by its index in the \
         running program's declaration table.",
        "Pass the original request with the tables from the same \
         program. On the checked path, use the dispatched HostCall.";

    NAMESPACE_INDEX: "NAT046", "native.namespace-index", Usage,
        "The host declaration's namespace index is outside the table.",
        "A declaration refers to a module by its index in the program's \
         namespace table. That index must name an existing row.",
        "Keep the declaration and namespace tables together. Pass the \
         tables from the program that made the request.";

    PROVIDER_MODULE: "NAT047", "native.provider-module", Usage,
        "The call names a different provider module.",
        "The module of the selected host declaration must match the \
         provider descriptor's module, even if the member names agree.",
        "Route the request using the declaration's full module name. \
         On the checked path, bind the intended provider's members.";

    ARGUMENT_COUNT: "NAT048", "native.argument-count", Usage,
        "The call has the wrong number of arguments.",
        "Each parameter in the host declaration takes one argument in \
         order. A unit parameter takes one value, unlike a declaration \
         with no parameters.",
        "Pass the request's original argument list with its program \
         tables. For a parameter of type (), supply Value::Unit.";

    REPEATED_REPLY: "NAT049", "native.repeated-reply", Usage,
        "The provider emitted more than one reply.",
        "The callback must emit exactly once. A second emission is \
         refused even if the first value was refused or the callback \
         returns a nonzero status.",
        "Choose the reply before emitting it. Call emit once and return \
         the corresponding status without sending another value.";

    MISSING_REPLY: "NAT050", "native.missing-reply", Usage,
        "The provider returned without emitting a reply.",
        "A status alone carries no value. Both a successful call and a \
         host fault require exactly one synchronous emission.",
        "Call emit once before returning. Supply the scalar result for \
         status 0 or a TEXT message for status 1.";

    PROVIDER_FAULT: "NAT051", "native.provider-fault", Fault,
        "The provider reported a host fault.",
        "A callback can emit a TEXT message and return status 1 instead \
         of returning a scalar result. The detail comes from the provider.",
        "Check the provider's message and the arguments of the call. \
         Consult the provider's requirements for this operation.";

    FAULT_TYPE: "NAT052", "native.fault-type", Type,
        "The provider reported a fault with a non-text value.",
        "Status 1 requires a TEXT reply, even when the declared result \
         of a successful call has another type.",
        "For a fault, emit one UTF-8 message with tag TEXT and return 1. \
         For success, emit the declared result and return 0.";

    CALL_STATUS: "NAT053", "native.call-status", Usage,
        "The provider returned an unrecognized call status.",
        "The callback returns 0 for a scalar result or 1 for a host \
         fault. The return value of emit reports a separate check.",
        "Return the status for the reply you emitted. Check that every \
         return path uses one of the two call statuses.";

    DECLARATION_TYPE: "NAT054", "native.declaration-type", Type,
        "The declaration uses a type outside the scalar ABI.",
        "Each parameter and the result must have the meaning of (), \
         prelude Integer, F64 or String. A type with the same name from \
         another module does not have that prelude meaning.",
        "Expose an operation with supported scalar parameters and \
         result, or use a host handler that supports the required types.";

    GENERIC_MEMBER: "NAT055", "native.generic-member", Type,
        "The selected member is generic.",
        "The scalar adapter needs fixed parameter and result tags when \
         it builds an offer. It cannot bind a scheme with type variables.",
        "Declare a concrete scalar operation for each type you need or \
         use a host handler that supports generic operations.";

    NULL_BUFFER: "NAT056", "native.null-buffer", Usage,
        "A nonempty native buffer has a null pointer.",
        "The emitted value and each nonempty text field need live \
         storage. A zero-length text field may have a null pointer.",
        "Supply the address of the initialized value or text for the \
         full borrow. Use length zero for empty text.";

    BUFFER_ALIGNMENT: "NAT057", "native.buffer-alignment", Usage,
        "The provider's buffer is not aligned for its elements.",
        "Reading an emitted FipeValue requires an address aligned for \
         that type on this target.",
        "Store the reply in a FipeValue or abi::Value and pass its \
         address to emit. Keep it alive until emit returns.";

    BUFFER_LENGTH: "NAT058", "native.buffer-length", Limit,
        "A native buffer exceeds the maximum byte length.",
        "A slice must fit in isize::MAX bytes. A text length counts \
         UTF-8 bytes and must fit in PTRDIFF_MAX on the supported target.",
        "Check the length and supply the actual initialized bytes in \
         one allocation. Split longer text across smaller operations.";

    PROVIDER_UTF8: "NAT059", "native.provider-utf8", Usage,
        "The provider supplied text outside UTF-8.",
        "The module name, declaration source and each TEXT reply are \
         UTF-8 byte strings. The detail gives the first byte of the \
         unreadable sequence, counting from zero.",
        "Encode the text as UTF-8 and pass its exact byte length. \
         Include all bytes of the last character.";

    INTEGER_FORM: "NAT060", "native.integer-form", Refused,
        "The native Integer argument uses the large integer form.",
        "The scalar ABI takes Value::Int, from -9223372036854775808 \
         through 9223372036854775807. Value::integer uses that form \
         whenever the number fits. The adapter refuses any Value::Big.",
        "Construct integers with Value::integer. For a number outside \
         the signed 64-bit range, use a host that carries larger integers \
         or agree on a text representation with the provider.";

    ARGUMENT_FLOAT: "NAT061", "native.argument-float", Refused,
        "The native F64 argument is not finite.",
        "An F64 parameter accepts finite values, including signed zero. \
         NaN and either infinity are outside the scalar ABI.",
        "Check the calculation before calling the provider and pass a \
         finite Value::F64. Handle a nonfinite result separately.";

    ARGUMENT_TYPE: "NAT062", "native.argument-type", Type,
        "A call argument has a different type from its parameter.",
        "The adapter checks each argument against its parameter in \
         order. It does not convert between scalar types or accept a \
         container in place of one scalar.",
        "Check the argument order. Supply Value::Unit, Value::Int, \
         Value::F64 or Value::Text according to the declaration.";

    REPLY_FLOAT: "NAT063", "native.reply-float", Refused,
        "The provider's FLOAT reply is not finite.",
        "A FLOAT reply must carry a finite F64. NaN and either infinity \
         cannot be copied into a Fipe value.",
        "Check the result before emitting it. For a calculation with \
         no finite result, emit a TEXT message and return status 1.";

    REPLY_TAG: "NAT064", "native.reply-tag", Usage,
        "The reply tag does not identify a scalar.",
        "ABI version 2 recognizes only UNIT (0), INTEGER (1), FLOAT (2) \
         and TEXT (3). A tag selects the field that the adapter reads.",
        "Initialize every reply field and set the tag using the matching \
         fipe.h or fipe_ffi::abi constant for the value you are sending.";

    SNAPSHOT_PATH: "NAT065", "native.snapshot-path", Usage,
        "The linked example needs an absolute declaration file path.",
        "The example reads the file named by its second argument. It \
         requires an absolute path and does not check the file suffix.",
        "Pass the full path to the api.fipi used to build the linked \
         example, or an exact copy of that file.";

    SNAPSHOT_READ: "NAT066", "native.snapshot-read", Io,
        "The linked example could not read the declaration file.",
        "The example reads the selected file before it compares the \
         declarations or calls a provider.",
        "Check the path and system detail. Pass an absolute path to a \
         readable file containing the declarations used for this build.";

    SNAPSHOT_UTF8: "NAT067", "native.snapshot-utf8", Usage,
        "The saved declaration file is not UTF-8.",
        "The linked example compares a UTF-8 declaration source with the \
         bytes embedded in the provider.",
        "Use the exact UTF-8 file that supplied the provider declarations \
         at build time.";

    SNAPSHOT_MODULE: "NAT068", "native.snapshot-module", Name,
        "The provider serves a different module from the selection.",
        "The linked example checks the descriptor's module name before \
         comparing declaration text. Matching text alone is insufficient.",
        "Select the provider built for the intended module. Both providers \
         in the example declare proof.ops.";

    SNAPSHOT_CONTENT: "NAT069", "native.snapshot-content", Refused,
        "The saved declaration file differs from the provider declarations.",
        "The linked example compares the exact bytes, including comments, \
         spaces and line endings.",
        "Pass the file used to build this provider. If the declarations \
         changed intentionally, rebuild the example with that file.";

    LINKED_ARGUMENTS: "NAT070", "native.linked-arguments", Usage,
        "The linked example needs exactly two arguments.",
        "The first argument selects a provider and the second names \
         the file to compare with its declarations.",
        "Run fipe-linked-provider-example c /absolute/path/to/api.fipi \
         or replace c with rust. Quote a path containing spaces.";

    LINKED_PROVIDER: "NAT071", "native.linked-provider", Usage,
        "The linked example does not recognize the provider selection.",
        "The first argument selects one of two implementations linked \
         into this example. Both names are lowercase.",
        "Use c for the C provider or rust for the Rust provider, then \
         give the absolute path to the saved declaration file.";

    LINKED_RESULT: "NAT072", "native.linked-result", Refused,
        "The linked provider returned different values from those expected.",
        "The example expects integer to echo 42 and text to echo hello. \
         A result can have the declared type but a different value.",
        "Check both echo operations in the selected provider. Return \
         each input unchanged and rebuild the linked example.";
}

/// Show controls and line separators as escapes in a native diagnostic
/// field. Keep printable punctuation in paths and external messages.
///
/// ```
/// use fipe_base::error::nat::visible;
/// let text = "Sam's \"file\"\\name\nnext\tline";
/// assert_eq!(visible(text).to_string(), "Sam's \"file\"\\name\\nnext\\tline");
/// assert_eq!(visible("é\u{2028}π").to_string(), r"é\u{2028}π");
/// ```
#[must_use]
pub fn visible(text: &str) -> impl core::fmt::Display + '_ {
    use core::fmt::Write as _;

    core::fmt::from_fn(move |f| {
        for ch in text.chars() {
            if super::needs_field_escape(ch) {
                write!(f, "{}", ch.escape_default())?;
            } else {
                f.write_char(ch)?;
            }
        }
        Ok(())
    })
}
