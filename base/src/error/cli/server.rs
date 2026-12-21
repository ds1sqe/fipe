macro_rules! with_server {
    ($($earlier:tt)*) => {
        catalogue! {
            $($earlier)*

            LSP_ARGUMENT_TEXT: "CLI120", "cli.lsp.argument-text", Usage,
                "The language server needs Unicode command arguments.",
                "The server reads the command name and every argument as \
                 text before it looks at any option. A name or argument \
                 cannot be read as Unicode.",
                "Check the command name, options and directory spelling. \
                 On Unix, pass UTF-8 text for each one. Run fipe-lsp \
                 --help to check the command.";

            LSP_ARGUMENT: "CLI121", "cli.lsp.argument", Usage,
                "The language server received an unexpected argument.",
                "The server accepts --host followed by a directory, or a \
                 help or version option on its own. It reads document \
                 names from the editor.",
                "Run fipe-lsp --help or fipe-lsp --version alone. For a \
                 session, run fipe-lsp with no arguments or supply --host \
                 and the directory.";

            LSP_READ: "CLI122", "cli.lsp.read", Io,
                "The language server could not read a message.",
                "Reading a header or body from standard input returned an \
                 I/O error. The server cannot continue from that point.",
                "Check the system message and the editor's connection to \
                 standard input. Reopen the connection, start a new server \
                 and initialize it.";

            LSP_WRITE: "CLI123", "cli.lsp.write", Io,
                "The language server could not write a message.",
                "Writing or flushing a reply or notification to standard \
                 output stopped with an I/O error. The client may have \
                 received only part of it.",
                "Check the system message. Have the editor read the \
                 server's standard output through shutdown. Start a new \
                 session and reopen edited documents.";

            LSP_HEADER_LINE: "CLI124", "cli.lsp.header-line", Limit,
                "A language server header line is too long.",
                "Each header line can use at most 8192 bytes including its \
                 LF or CRLF ending. A longer line ends the session before \
                 the body is read.",
                "Remove unnecessary header text. Send a short \
                 Content-Length line followed by the empty separator and \
                 the body in a new session.";

            LSP_HEADERS: "CLI125", "cli.lsp.headers", Limit,
                "The language server header section is too long.",
                "The server counts up to 32768 bytes for all header lines \
                 together, including their line endings and the empty \
                 separator.",
                "Remove unnecessary headers and blank lines. Start a new \
                 session and send one Content-Length header and one empty \
                 line before each body.";

            LSP_HEADER_TEXT: "CLI126", "cli.lsp.header-text", Syntax,
                "A language server header is not UTF-8 text.",
                "The server reads every header line as UTF-8, including \
                 lines whose fields it does not use.",
                "Start a new session. Write the header names and the \
                 decimal Content-Length in ASCII and end each line with \
                 CRLF.";

            LSP_MISSING_LENGTH: "CLI127", "cli.lsp.missing-length", Syntax,
                "A language server message has no Content-Length header.",
                "The server needs a byte count before the empty line that \
                 separates headers from the body. An empty line on its own \
                 ends header reading.",
                "Start a new session. Send Content-Length with the byte \
                 count of the UTF-8 JSON body, an empty line and then that \
                 body.";

            LSP_LENGTH: "CLI128", "cli.lsp.length", Syntax,
                "The language server cannot read the message length.",
                "The last Content-Length value must be a decimal byte \
                 count from 0 through 18446744073709551615. A separate \
                 size limit applies to the body.",
                "Start a new session. Send one Content-Length header with \
                 the exact number of bytes in the UTF-8 JSON body, \
                 followed by an empty line.";

            LSP_BODY_SIZE: "CLI129", "cli.lsp.body-size", Limit,
                "The language server message exceeds 64 MiB.",
                "The server reads and discards a body longer than 67108864 \
                 bytes. It reports the refusal only after the full body \
                 arrives.",
                "Keep each complete JSON message within the limit. For an \
                 open document, send smaller incremental changes with \
                 ranges in the agreed position encoding.";

            LSP_JSON: "CLI130", "cli.lsp.json", Syntax,
                "The language server could not read the JSON body.",
                "The declared bytes must contain one complete JSON value \
                 in UTF-8. A length counted in characters can leave a \
                 value incomplete.",
                "Check the JSON near the reported position. Encode the \
                 complete request as UTF-8 and count its bytes for \
                 Content-Length.";

            LSP_METHOD: "CLI131", "cli.lsp.method", Usage,
                "A language server request needs a method name.",
                "A request names the operation in a string field called \
                 method. The server uses the id field to associate its \
                 reply with the request.",
                "Send a request object with a string method and an id. \
                 Start a new session with the initialize request.";

            LSP_NOT_INITIALIZED: "CLI132", "cli.lsp.not-initialized", Refused,
                "The language server is waiting for initialization.",
                "Ordinary requests need a successful initialize reply. A \
                 refused initialization leaves the server waiting.",
                "Check any earlier initialization message. Correct the \
                 settings and send initialize again. Wait for success \
                 before requesting editor operations.";

            LSP_SHUTDOWN: "CLI133", "cli.lsp.shutdown", Refused,
                "The language server has shut down.",
                "After a successful shutdown request the server accepts no \
                 more requests. It waits for exit or the end of input.",
                "Send the exit notification. For more editing, start a new \
                 server, initialize it and reopen your documents.";

            LSP_INITIALIZED: "CLI134", "cli.lsp.initialized", Refused,
                "The language server has already been initialized.",
                "A successful initialize request fixes the session \
                 settings. A second initialize cannot replace them.",
                "Continue with ordinary editor requests. To change \
                 initialization settings, send shutdown, wait for its \
                 reply, send exit and start a new session.";

            LSP_UNSUPPORTED: "CLI135", "cli.lsp.unsupported", Usage,
                "The language server does not support this request method.",
                "Request method names must match the operations offered by \
                 the server. Notifications such as textDocument/didOpen \
                 have no request id.",
                "Check the method spelling and the capabilities in the \
                 initialize reply. For hover use textDocument/hover with \
                 an open document and a position.";

            LSP_PARAMS: "CLI136", "cli.lsp.params", Usage,
                "The language server cannot read the request parameters.",
                "Each method has its own required fields and value types. \
                 A position needs zero-based line and character numbers \
                 that fit unsigned 32-bit integers.",
                "Check params against the named method and the reported \
                 value. For textDocument/hover supply textDocument.uri and \
                 a position with line and character.";

            LSP_INTERFACES: "CLI137", "cli.lsp.interfaces", Usage,
                "The editor's declarations setting must be an array.",
                "The declarations field of initializationOptions lists \
                 declaration files in dependency order, even when there \
                 is only one file. An initialize request that still \
                 sends the earlier field name interfaces is refused with \
                 this entry. The code keeps that earlier word.",
                "Place each selection in the array. Omit declarations or \
                 use an empty array if no additional declarations are \
                 needed. Rename an interfaces field to declarations.";

            LSP_INTERFACE: "CLI138", "cli.lsp.interface", Usage,
                "An editor declaration file selection needs a module and \
                 a path.",
                "Every item in initializationOptions.declarations must \
                 give both module and path as strings. The file name alone \
                 cannot select the module. The code keeps the earlier word \
                 interface for these files.",
                "Set module to the intended dotted module name and path to \
                 the absolute filesystem path of its readable .fipi file.";

            LSP_HOST: "CLI139", "cli.lsp.host", Usage,
                "The editor's host selection needs a directory path.",
                "The host field of initializationOptions must be a \
                 nonempty string naming the directory of host declaration \
                 files.",
                "Supply a readable directory as a string. A relative path \
                 starts at the server's working directory. Omit host to \
                 keep the command-line selection.";

            LSP_RESOLVE_INTERFACE: "CLI140", "cli.lsp.resolve-interface", Io,
                "The language server could not resolve a selected \
                 declaration file path.",
                "After loading the declarations, the server records the \
                 path each selection resolves to. The name must still \
                 refer to the file at that step. The code keeps the \
                 earlier word interface for these files.",
                "Check the system message, directory and any links in the \
                 selected path. Restore the intended file and retry \
                 initialize with the same selection.";

            LSP_FORMATTING: "CLI141", "cli.lsp.formatting", Usage,
                "The editor's formatting settings must form an object.",
                "The formatting field of initializationOptions maps \
                 setting names to their values. A single number or style \
                 name cannot supply that mapping.",
                "Use a JSON object such as {\"width\": 80} for formatting, \
                 or omit the field to use file settings and defaults.";

            LSP_WIDTH_TYPE: "CLI142", "cli.lsp.width-type", Usage,
                "The editor's formatting width must be a number.",
                "The width field of initializationOptions.formatting takes \
                 a JSON number. A string containing digits has a different \
                 type.",
                "Supply an integer from 1 through 4096 without quotes. For \
                 example, use {\"width\": 80} as the formatting object.";

            LSP_STYLE_TYPE: "CLI143", "cli.lsp.style-type", Usage,
                "The editor's formatting style must be a string.",
                "In initializationOptions.formatting only width takes a \
                 number. Each style setting needs one JSON string.",
                "Check the setting name and use a supported string value. \
                 For example, use {\"body\": \"compact\"} as the \
                 formatting object.";

            LSP_FORMAT_INTERFACE: "CLI144", "cli.lsp.format-interface", Refused,
                "The language server cannot format a selected declaration \
                 file.",
                "The editor's formatting operation works on scripts. A \
                 selected .fipi buffer supplies host declarations instead. \
                 The code keeps the earlier word interface for these \
                 files.",
                "Request formatting on an open .fipe script. To change a \
                 selected declaration, edit its text directly and check \
                 the new diagnostics.";

            LSP_DOCUMENT: "CLI145", "cli.lsp.document", Refused,
                "The language server needs an open script for this \
                 operation.",
                "Formatting and rename use the current document text. A \
                 closed document or a selected declaration file has no \
                 ordinary open script for these requests.",
                "Send textDocument/didOpen with the script and its text. \
                 Use the same URI for the request. Edit selected declaration \
                 file text directly.";

            LSP_RENAME_MEMBER: "CLI146", "cli.lsp.rename-member", Refused,
                "The language server cannot rename a field or member.",
                "A field or member can appear on values of different \
                 types. The rename operation can select the head of a \
                 chain but cannot update a member throughout the program. \
                 A field label in a record, as in Point { answer: answer }, \
                 names a field of the record type: it is neither the \
                 value after the colon nor the type.",
                "Edit the declaration and the uses of that field or member \
                 by hand. To rename the value or type at the head of the \
                 chain, place the cursor on its name. For a field label, \
                 rename the value after the colon, or the record type at \
                 its own name.";

            LSP_RENAME_EXTERNAL: "CLI147", "cli.lsp.rename-external", Refused,
                "This rename requires a change outside the editable sources.",
                "The language server cannot change prelude, command or \
                 host declarations or aliases declared outside the script \
                 and its file modules.",
                "Choose a binding in the script or a file module. To \
                 change only the local spelling of an import, give it an \
                 explicit alias and rename the alias.";

            LSP_RENAME_LINE: "CLI148", "cli.lsp.rename-line", Refused,
                "The name was defined on a session line.",
                "A session line is outside the files that the editor can \
                 update during rename.",
                "Change the binding and its uses in the session input, or \
                 put the binding in a script and rename it there.";

            LSP_RENAME_MODULE: "CLI149", "cli.lsp.rename-module", Refused,
                "The language server cannot rename a module directly.",
                "A file module takes its name from its .fipe file. In a \
                 host directory, the module files also supply the names. \
                 An explicit declaration file selection takes the name \
                 from the module field. Renaming the .fipi file leaves \
                 that name unchanged.",
                "To change the local name, give the import an unused \
                 alias. For example, if math exports n, write use math as \
                 tools and refer to tools.n. Renaming tools changes only \
                 the alias and its uses.";

            LSP_RENAME_TARGET: "CLI150", "cli.lsp.rename-target", Refused,
                "There is no editable name at this position.",
                "Rename needs a binding or reference the server can locate \
                 in a script or file module. A word in ordinary text need \
                 not refer to a binding.",
                "Place the cursor on the declaration or a resolved use. \
                 Check the current document text and the agreed position \
                 encoding.";

            LSP_RENAME_NAME: "CLI151", "cli.lsp.rename-name", Usage,
                "The replacement must be one name with the same initial \
                 case.",
                "The entire replacement must spell one name segment. If \
                 the original starts with an uppercase ASCII letter, the \
                 new name must also start with one. Otherwise, start \
                 with a lowercase ASCII letter or an underscore. Use only \
                 ASCII letters, digits and underscores after that first \
                 character. Keywords cannot be names.",
                "Choose an unused name such as step for inc or Shape for \
                 Point. Omit dots, spaces, line endings and comments. \
                 Apply the edits in every affected file.";

            LSP_RENAME_SELF: "CLI152", "cli.lsp.rename-self", Usage,
                "A module alias cannot be renamed to self.",
                "The name self selects a child import relative to its \
                 owner. It cannot replace a module alias in a rename \
                 request.",
                "Choose another unused alias such as tools and apply the \
                 edits to the alias and its uses.";

            LSP_RENAME_CONFLICT: "CLI153", "cli.lsp.rename-conflict", Name,
                "The replacement name is already in use.",
                "The server checks the current script and the files it \
                 would edit. An existing use of the new spelling could \
                 change which binding a name refers to.",
                "Choose a name unused across those files, keeping the \
                 same initial case. If you need the existing spelling, \
                 rename the other binding first.";

            LSP_RENAME_DISCARD: "CLI154", "cli.lsp.rename-discard", Name,
                "Renaming this binding to _ would discard it.",
                "In _ = 4 or _ => 4, the pattern _ binds no name. Uses \
                 of the original name would lose their binding. A value \
                 or module import alias and a parameter with a default \
                 can still be named _.",
                "Choose an unused name such as _v. Apply the edits to \
                 the definition and its uses in every affected file.";

            LSP_RENAME_PATH: "CLI155", "cli.lsp.rename-path", Refused,
                "The editor cannot address a file that needs an edit.",
                "Rename needs a file URI that identifies each affected \
                 script exactly. If the path changes when read back from \
                 its URI, the editor could change a different file.",
                "Give the file a name the editor can open, such as \
                 client.fipe. Update any references to its path, reopen \
                 the file and try the rename again.";

            LSP_RENAME_IMPORT: "CLI156", "cli.lsp.rename-import", Refused,
                "One import needs both the type and the constructor.",
                "A type and a separately declared constructor can share \
                 a name or be exported under the same alias. Changing \
                 the import to follow one would leave the other out of \
                 scope.",
                "Import the module and qualify each use. For example, \
                 replace use lib.Light with use lib and write \
                 p: lib.Light = lib.Light. Rename the first Light for \
                 the type or the second for the constructor. If bridge \
                 exports both with pub use lib.Light, change it to \
                 pub use lib. Update clients to use bridge.lib and \
                 qualify their uses too.";

            LSP_RENAME_SHORTHAND: "CLI157", "cli.lsp.rename-shorthand", Refused,
                "A record field and its value share one name here.",
                "In Point { answer } the word answer is the field and \
                 also the value or binding. Changing it would change \
                 which field the program reads or writes, and rename \
                 does not change fields. The word can be at the cursor or \
                 in another script that the rename reaches. For a word at \
                 the cursor the message gives no place; for another one it \
                 gives that file and place.",
                "Write both names where the word is: at the cursor, or at \
                 the file and place the message gives, such as Point { \
                 answer: answer, .. } = make for a pattern or Point { \
                 answer: answer } for a construction. Then rename the \
                 name after the colon.";

            INTERFACE_OUTPUT: "CLI158", "cli.interface-output", Usage,
                "The interface command needs an output path.",
                "Writing an interface file needs -o to name the file. The \
                 command writes it through a temporary file beside the \
                 output and then renames it.",
                "Give -o followed by a path in an existing directory, for \
                 example -o std.fipei.";

            INTERFACE_PACKAGE: "CLI159", "cli.interface-package", Usage,
                "The interface command needs a package name.",
                "An interface file records the package it describes. Both \
                 the write and the check read the name from --package.",
                "Give --package followed by the name, for example \
                 --package std.";

            INTERFACE_EXPORT: "CLI160", "cli.interface-export", Usage,
                "Writing an interface file needs at least one export.",
                "The file lists the public names of the library, and the \
                 command takes each from an --export option. It does not \
                 list the names of a module by itself.",
                "Give --export followed by a path such as std.path.parse. \
                 Repeat the option for each name.";

            INTERFACE_MODE: "CLI161", "cli.interface-mode", Usage,
                "The options do not belong to one interface command.",
                "The command writes a file, checks one with --check, or \
                 shows one with --show. The -o, --export, --previous and \
                 --force options belong to the write, --revision belongs \
                 to the check, and --show takes no option besides its \
                 file.",
                "Run the write, the check and the view as separate \
                 commands, each with only its own options.";

            INTERFACE_REVISION: "CLI162", "cli.interface-revision", Usage,
                "The check needs a revision given as a whole number.",
                "The check compares the file with one revision of the \
                 package. --revision takes decimal digits only, from 0 \
                 through 18446744073709551615, with no sign, and the check \
                 needs it.",
                "Give --revision followed by the number the file should \
                 hold, for example --revision 1.";

            INTERFACE_LEGACY: "CLI163", "cli.interface-legacy", Usage,
                "The legacy profile has no library to describe.",
                "An interface file describes the sources of a library. The \
                 legacy profile checks a program against the host \
                 declarations only and holds none.",
                "Use --host-profile standard or none, or leave the option \
                 out; the interface command takes standard by default.";

            INTERFACE_OPERAND: "CLI164", "cli.interface-operand", Usage,
                "The interface command takes no operand.",
                "Every input of the command is the value of an option: \
                 --check names the file to check and --show the file to \
                 show. The command does not read the sources of a \
                 program.",
                "Give each input after its option, for example --show \
                 followed by the file.";

            INTERFACE_TEXT: "CLI165", "cli.interface-text", Usage,
                "The package name or an export path is not Unicode text.",
                "Both are names inside the file, and the file holds names \
                 as UTF-8. The command cannot turn other bytes into a name.",
                "Give the name as UTF-8 text.";

            INTERFACE_EXISTS: "CLI166", "cli.interface-exists", Usage,
                "The output file exists and was not named to be replaced.",
                "The command replaces an existing file or link only when \
                 --previous names that same file, so that the new revision \
                 follows it, or when --force is given. It leaves the file \
                 as it was. A second command that writes the same new path \
                 at the same time gets this entry too.",
                "Write to a new path, give --previous with the existing \
                 file to write its next revision, or give --force to \
                 replace it. A directory at the output path is never \
                 replaced: it raises the write entry, so choose another \
                 path.";

            INTERFACE_READ: "CLI167", "cli.interface-read", Io,
                "The interface command could not read a file.",
                "The check reads the file named by --check, the view reads \
                 the file named by --show, and the write reads the file \
                 named by --previous. The command reads at most the size \
                 limit of an interface file and a longer file is refused \
                 as too large.",
                "Check the path and the system message, then give a \
                 readable file.";

            INTERFACE_WRITE: "CLI168", "cli.interface-write", Io,
                "The interface command could not write the output file.",
                "The command writes the bytes to a new temporary file in \
                 the directory of the output and renames it to the output; \
                 when the output is new it links the temporary file to the \
                 output instead, so that a file made meanwhile is not \
                 replaced. A failure leaves the output as it was and \
                 removes the temporary file. A directory at the output \
                 path, or a file system that refuses links, also stops it.",
                "Check that the directory exists and takes new files, and \
                 read the system message.";
        }
    };
}

pub(super) use with_server;
