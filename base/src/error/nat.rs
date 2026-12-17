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
        "Headers, profiles, text and numbers must fit their formats. \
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
        "The legacy unit does not start with the program entry.",
        "The first source row must be named main. The remaining rows \
         describe the host.",
        "Pass the main text to Unit::new_checked, or put the main row \
         first when assembling a unit.";

    DEFECT: "NAT012", "native.defect", Defect,
        "The native tools reached an inconsistent internal state.",
        "A script check without diagnostics must yield executable code. \
         The runtime may only send a frame on an active host pipe.",
        "Report the detail with the Fipe revision, build command, \
         sources and steps needed to repeat the result.";

    LEGACY_ENVELOPE: "NAT013", "native.legacy-envelope", Usage,
        "The Legacy profile cannot build a library envelope.",
        "Only the Standard and None profiles supply the prepared \
         library that an envelope carries.",
        "For Legacy, pass the host sources and files to Unit::build \
         or Unit::new_checked. Use Envelope for a library profile.";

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
