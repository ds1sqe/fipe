catalogue! {
    READ: "HST001", "host.read", Io,
        "A source file could not be read as text.",
        "The loader needs the complete UTF-8 text of the entry and each \
         file it reads for an import.",
        "Check the reported path and the system message. Supply a \
         readable file there and save its text as UTF-8.";

    MISSING_OWNER: "HST002", "host.missing-owner", Name,
        "The fragment's owner is missing from the source graph.",
        "Graph::with_imports takes the entry as None. A named owner must \
         be a file module already loaded into this graph.",
        "For the entry pass None. For an imported file pass its full \
         stem from Graph::files, including any parent module names.";

    SHADOWED: "HST003", "host.shadowed", Name,
        "An adjacent path conflicts with an import from the prepared library.",
        "The loader checks host declarations first. If the source profile's \
         prepared library supplies the import root, the loader refuses \
         a file or directory named <root>.fipe beside the entry without \
         reading it. For use std.path the root is normally std and the \
         path is std.fipe. An alias can change the root, so follow the \
         name in the message.",
        "To use the source profile library, move the adjacent path aside. To \
         use a local module, give its file a distinct name and update \
         the imports and references to it.";

    HOST_MAIN: "HST004", "host.main", Name,
        "No tool of this release raises this error.",
        "Release 0.2.4 refused a host source named main in the REPL, \
         the debugger and the native tool, because main named the program \
         entry. The entry is now marked, not named, so main is an ordinary \
         module name and a host module or a file module may have it.",
        "Nothing to do. A message with this id comes from a tool older \
         than 0.2.5; use the tool of this release, or rename the host \
         module, for example to tools, and update its uses.";

    OUTPUT: "HST005", "host.output", Io,
        "The host already has an output error.",
        "A previous write or flush left the host's output streams \
         unavailable. The host refuses another run before reading input.",
        "Check the writer's message. Replace both writers with \
         Host::streaming before starting another run.";

    INPUT_SPOT: "HST006", "host.input-spot", Refused,
        "The open spot does not take host text or bytes.",
        "The host can fill a single open spot with String or Vec<U8>. \
         A vector of integers has the same input form as Vec<U8>. \
         The reader refuses another spot type before reading input.",
        "Give the last function a String or Vec<U8> parameter and \
         convert the input in the function. For text, try a binding \
         size: String -> Integer = s => len s and end with size.";

    INPUT_READ: "HST007", "host.input-read", Io,
        "The host could not finish reading the input.",
        "The reader needs all the bytes through the end of the stream. \
         A read can stop with an error after consuming some bytes.",
        "Check the reader's message. Restore the stream or supply a \
         fresh reader with the complete input before trying again.";

    INPUT_UTF8: "HST008", "host.input-utf8", Refused,
        "The input for a text spot is not UTF-8.",
        "The host reads the whole input before decoding it for a String \
         spot. Every byte must belong to a valid UTF-8 sequence.",
        "Encode the input as UTF-8. For binary data, take a Vec<U8> \
         spot instead and handle the bytes in the program.";

    CACHE_IO: "HST009", "host.cache.io", Io,
        "The cache could not use a directory or read an entry.",
        "Opening the cache can require creating a directory, finding \
         its full path or reading directory information. Reading an \
         entry also requires its build directory and the entry file.",
        "Check the reported path and system message. For a missing \
         entry, run the check again without reusing that entry. Choose \
         a usable cache root if the directory cannot be opened.";

    CACHE_DIRECTORY: "HST010", "host.cache.directory", Refused,
        "The cache cannot use this path as a directory.",
        "The resolved root, layout and build directories must be plain \
         directories without group or other write bits. On Linux, when \
         the process owner is known, the directory owner must match. \
         Outside Unix the owner cannot be checked, so every directory \
         is refused.",
        "On Unix, use a directory of your own, for example one created \
         with mode 0700. Keep the layout and build directories there as \
         ordinary directories. Elsewhere, run without a cache.";

    CACHE_NAME: "HST011", "host.cache.name", Usage,
        "The cache entry name has the wrong form.",
        "A name has the form build/kind-key. The build and key have \
         16 and 64 lowercase hexadecimal digits respectively. The kind \
         has 1 to 16 lowercase ASCII letters.",
        "Pass the exact entry name supplied to the store, including \
         the build directory, without the cache root or layout prefix.";

    CACHE_HEADER: "HST012", "host.cache.header", Corrupt,
        "The file does not begin with the expected cache header.",
        "The header must contain the format marker fipest02, the \
         requested entry name and a line feed, in that order.",
        "Check that the cache and entry name belong together. Treat \
         this file as a miss and repeat the check to store a fresh entry.";

    CACHE_CHECKSUM: "HST013", "host.cache.checksum", Corrupt,
        "A cache entry has a missing or mismatched checksum.",
        "After the header, the file must contain an eight-byte checksum \
         followed by the exact bytes it describes.",
        "Treat the entry as a miss. Repeat the check and store the \
         complete result with Cache::put.";

    ARGUMENT_COUNT: "HST014", "host.argument-count", Limit,
        "The host received too many script arguments.",
        "The environment accepts at most 4096 arguments, including \
         empty arguments. It checks the count first.",
        "Pass at most 4096 arguments. For a longer list, read the data \
         through an input spot and keep the options as arguments.";

    ARGUMENT_LENGTH: "HST015", "host.argument-length", Limit,
        "One script argument is too long.",
        "Each argument can contain up to 65536 UTF-8 bytes. Argument \
         indices start at zero in the list supplied to the environment.",
        "Count bytes in the indicated argument. For larger data, pass \
         it as input and keep a short option in the argument list.";

    ARGUMENT_TOTAL: "HST016", "host.argument-total", Limit,
        "The script arguments together are too long.",
        "The sum of the UTF-8 byte lengths of all arguments must be at \
         most 1048576. The environment checks this after each argument \
         has passed its own checks.",
        "Count bytes across the list. Move large data to an input spot \
         and pass only the options as arguments.";

    ARGUMENT_NUL: "HST017", "host.argument-nul", Usage,
        "A script argument contains NUL.",
        "The environment requires each argument to be free of NUL. \
         The index counts from zero in the supplied argument list.",
        "Check the indicated argument. Omit an extra terminator or, \
         if NUL is part of the data, pass the data through an input spot.";

    ARGUMENT_UTF8: "HST018", "host.argument-utf8", Usage,
        "A command argument is not UTF-8.",
        "The selected source profile requires command arguments as text. \
         The fipe command checks file names and options too. A built \
         Standard program checks the arguments after its own name.",
        "Check the escaped bytes in the reported argument. Use a UTF-8 \
         file name or option and encode script arguments as UTF-8. \
         Pass binary input through a Vec<U8> spot.";

    CONFIGURATION: "HST019", "host.configuration", Refused,
        "The editor could not load host declarations or an imported file.",
        "If you select a host directory, the editor must be able to \
         read it and load its .fipe files as UTF-8 declarations that \
         check together. A selected import must also be readable as \
         UTF-8, even when another file could supply the same name.",
        "Check the path and detail in the message. For a host, check \
         the directory, module names and reported declarations. For \
         an import, check the selected file and save it as UTF-8.";

    INTERFACE_PATH: "HST020", "host.interface-path", Usage,
        "The selected declaration file needs an absolute .fipi path.",
        "Each declaration file path must be an absolute filesystem path \
         with the extension .fipi. The editor does not expand a \
         relative path or convert a file URI in this setting. The code \
         keeps the earlier word interface for these files.",
        "Set path to the full native path of the declaration file, \
         including its file name and .fipi extension.";

    INTERFACE_DUPLICATE: "HST021", "host.interface-duplicate", Name,
        "The same host module was selected twice.",
        "Each selected module must have a distinct name across host \
         files and selected declaration files. Repeating the same \
         module and path also counts as a second selection. The code \
         keeps the earlier word interface for these files.",
        "Compare both paths in the message. Keep one source for the \
         module. If you need both, give them separate module names \
         and update the imports.";

    INTERFACE_READ: "HST022", "host.interface-read", Io,
        "The selected declaration file could not be read as text.",
        "The editor needs the complete UTF-8 declaration text at the \
         selected path when no open text supplies it. The code keeps \
         the earlier word interface for these files.",
        "Check the path and system message. Restore a readable UTF-8 \
         file there, then retry initialization or notify the server \
         of the file change.";

    INTERFACE_BUFFERS: "HST023", "host.interface-buffers", Refused,
        "Open documents disagree on the text of one selected \
         declaration file.",
        "The original path and the path it resolved to at initialization \
         identify the same selection. All open documents matching either \
         path must have identical text. The code keeps the earlier word \
         interface for these files.",
        "Compare the two documents in the message. Keep the intended \
         edits and make their texts identical, or close one document \
         after saving any edits you need.";

    INTERFACE_TARGET: "HST024", "host.interface-target", Refused,
        "The selected declaration file path now resolves to another \
         path.",
        "The editor keeps the path it resolved at initialization. A \
         change to a link in the selected path can make it name a \
         different file on reload. The code keeps the earlier word \
         interface for these files.",
        "Restore the original target and notify the server of the \
         change, or start a new server to select the new target.";
}
