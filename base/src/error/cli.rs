mod server;

// Append new CLI entries after the last entry in server.rs and add each
// id and code to cli.ids. The macro expands the whole family here.
server::with_server! {
    MISSING_COMMAND: "CLI001", "cli.missing-command", Usage,
        "The fipe command needs an argument.",
        "The first argument selects the operation, including help and \
         version information.",
        "Run fipe help to list the commands or fipe --version to see the \
         installed version.";

    COMMAND: "CLI002", "cli.command", Usage,
        "The first argument does not name a fipe command.",
        "A script path or a command option alone does not select the \
         operation.",
        "Check the spelling with fipe help. To run a script, put run before \
         its path, for example fipe run main.fipe.";

    VERSION_OPERAND: "CLI003", "cli.version-operand", Usage,
        "The version request has an extra argument.",
        "The --version option prints the installed version and takes no \
         other arguments.",
        "Use fipe --version alone. Run any other command separately.";

    OPTION: "CLI004", "cli.option", Usage,
        "This command does not recognize the option.",
        "Each command takes its own options. A leading dash can also make a \
         file name look like an option.",
        "Check the command's usage. Prefix a file name with ./ if it begins \
         with a dash. In fipe run, put script arguments after --.";

    MISSING_VALUE: "CLI005", "cli.missing-value", Usage,
        "A command option is missing its value.",
        "The option takes the next argument as its value, and there is no \
         next argument.",
        "Supply the value immediately after the option. Quote a path \
         containing spaces so the shell passes it as one argument.";

    BUDGET: "CLI006", "cli.budget", Usage,
        "The budget is not an unsigned 64-bit integer.",
        "The --budget and --compile-budget options take decimal whole \
         numbers from 0 through 18446744073709551615.",
        "Give the intended count in decimal digits without spaces or \
         separators, for example --budget 1000000.";

    REPEATED_OPTION: "CLI007", "cli.repeated-option", Usage,
        "An option that can occur only once was repeated.",
        "The --host-profile and --no-args options can each appear at most \
         once. The doc command also takes -o only once, even if both \
         occurrences name the same directory. The fmt command takes \
         --check and --declarations at most once each. The interface \
         command takes each of --check, --package, --previous, -o, \
         --revision, --force and --host-profile at most once.",
        "Keep one copy of the reported option with its intended value if it \
         takes one. Check options added by a calling script too.";

    SOURCES: "CLI008", "cli.sources", Usage,
        "The source selection is not recognized.",
        "The --host-profile option selects the sources available when \
         checking the program. Its value must match a name exactly.",
        "Choose legacy for the default host declarations, standard for the \
         portable library or none for its pure subset. The interface \
         command describes a library, so it takes standard or none and \
         refuses legacy with its own entry.";

    MISSING_SOURCE: "CLI009", "cli.missing-source", Usage,
        "The command needs a source file.",
        "The run, build, doc and test commands each take one entry file. \
         The check and fmt commands take one or more files, except when \
         fmt runs alone with --generate-config. An option value does not \
         count as a file argument.",
        "Supply the source path as a separate argument. For fipe run, put \
         it before any -- that starts the script's arguments.";

    SCRIPT_OPERAND: "CLI010", "cli.script-operand", Usage,
        "The run command has an extra file argument.",
        "The first file names the entry. The run command treats a second \
         operand before -- as another file.",
        "Keep one entry file. Put -- before the first script argument, for \
         example fipe run main.fipe -- input.csv.";

    EXTRA_SOURCE: "CLI011", "cli.extra-source", Usage,
        "The command has more than one source file.",
        "The build, doc and test commands each take one entry file and \
         read the modules it imports.",
        "Keep one entry file. Use -o for the executable in build or the \
         new directory in doc. The test command takes no output path. \
         Run separate commands for independent entry files.";

    REPL_OPERAND: "CLI012", "cli.repl-operand", Usage,
        "The repl command has an unexpected operand.",
        "The interactive session reads its entries from standard input. \
         Command line arguments select session options.",
        "Start fipe repl with the intended options. To load a module, enter \
         :load followed by its path at the prompt.";

    BUILD_OUTPUT: "CLI013", "cli.build-output", Usage,
        "The build command needs an output path.",
        "The -o option names the executable to write.",
        "Give -o followed by a path in an existing directory, for example \
         fipe build main.fipe -o main --runtime libfipe_native_runtime.a.";

    DECLARATIONS_DIRECTORY: "CLI014", "cli.declarations-directory", Usage,
        "The host-declarations command needs one directory argument.",
        "The command writes the standard host declarations together in one \
         new directory.",
        "Give one new directory name under an existing parent, for example \
         fipe host-declarations decl. Quote a path with spaces.";

    DECLARATIONS_OPTION: "CLI015", "cli.declarations-option", Usage,
        "The host-declarations directory looks like an option.",
        "The command takes no options and refuses an argument starting with \
         a dash.",
        "For a directory name beginning with a dash, give an explicit path \
         such as ./-decl.";

    DECLARATIONS_CREATE: "CLI016", "cli.declarations-create", Io,
        "The command could not create the declarations directory.",
        "The destination must be new. The command creates only the last \
         directory in the path.",
        "Check the path and system message. Choose an unused name under an \
         existing parent where you can create a directory.";

    DECLARATIONS_WRITE: "CLI017", "cli.declarations-write", Io,
        "The command could not write a declaration file.",
        "Each file is created separately. The command leaves the incomplete \
         directory in place if a file cannot be created or written in full.",
        "Inspect the directory and the reported system message. Correct the \
         cause and export again to a new directory.";

    WRITE_ROOTS: "CLI018", "cli.write-roots", Io,
        "The command could not resolve a write directory.",
        "The legacy host resolves the working directory and each directory \
         supplied with --allow-write before it can run.",
        "Check the working directory and each --allow-write path against \
         the system message. Supply existing directories the process can \
         reach.";

    ALLOW_WRITE: "CLI019", "cli.allow-write", Usage,
        "The source selection does not allow --allow-write.",
        "The standard and none selections provide no write roots.",
        "Omit --allow-write for these sources. If the program uses the \
         legacy host's file operations, check it with the legacy sources \
         and choose the write directories there.";

    REPEATED_BUDGET: "CLI020", "cli.repeated-budget", Usage,
        "The command has more than one run budget.",
        "With --host-profile standard or none, run and repl accept --budget \
         at most once.",
        "Keep one --budget with the intended count. In the REPL, use \
         --compile-budget for the separate compile-time count.";

    RUN_DASH: "CLI021", "cli.run-dash", Usage,
        "The command does not accept - as the run file with these sources.",
        "With --host-profile standard or none the run command needs a \
         source path. Standard input supplies data to a script with an \
         input spot.",
        "Save the program in a file and pass its path. For a file literally \
         named -, use ./-.";

    NO_SCRIPT_ARGUMENTS: "CLI022", "cli.no-script-arguments", Usage,
        "The none source profile takes neither script arguments nor --no-args.",
        "The pure library does not include std.env. The --no-args option \
         asks env.args to report that arguments are unavailable.",
        "With --host-profile none, omit --no-args and any arguments after \
         --. For std.env arguments, use --host-profile standard.";

    NO_ARGS_SOURCES: "CLI023", "cli.no-args-sources", Usage,
        "The --no-args option needs the standard sources.",
        "The legacy source selection uses cli.args. Only the standard \
         selection can make env.args report unavailable arguments.",
        "Omit --no-args to use the legacy sources. For std.env, use \
         --host-profile standard --no-args.";

    SCRIPT_ARGUMENTS: "CLI024", "cli.script-arguments", Usage,
        "The script arguments are both supplied and marked unavailable.",
        "Under standard, --no-args makes env.args return Err Unavailable. A \
         nonempty list after -- asks it to return the supplied list.",
        "To supply the list, omit --no-args. For unavailable arguments, \
         remove every argument after --. For Ok [] omit both the flag and \
         the list.";

    ERROR_KEY: "CLI025", "cli.error-key", Usage,
        "No diagnostic has this ID or code.",
        "A help lookup requires a complete ID or dotted code with matching \
         case.",
        "Copy the ID or code from the diagnostic, for example fipe help \
         error TYP004 or fipe help error type.mismatch. Use fipe help error \
         to list the families.";

    STDOUT: "CLI026", "cli.stdout", Io,
        "The command could not finish writing standard output.",
        "The reader may have closed the pipe or the destination may have \
         stopped accepting data. Some output may already have reached it.",
        "Check the destination and the system message. Keep the reader open \
         through the end of output. Check any effects of the command before \
         repeating it.";

    DOC_OUTPUT: "CLI027", "cli.doc-output", Usage,
        "The doc command needs an output directory.",
        "The command writes its Markdown pages together in a new directory \
         named by -o.",
        "Give -o followed by an unused directory name under an existing \
         parent, for example fipe doc main.fipe -o pages.";

    DOC_CREATE: "CLI028", "cli.doc-create", Io,
        "The doc command could not create the output directory.",
        "The destination must be new. The command creates only the last \
         directory in the path and leaves existing destinations alone.",
        "Check the path and system message. Choose an unused name under \
         an existing parent where you can create a directory.";

    DOC_WRITE: "CLI029", "cli.doc-write", Io,
        "The doc command could not create or finish writing a page.",
        "The command creates each page separately. For an imported file \
         the page name contains two hexadecimal digits per byte of its \
         full stem. This can exceed the filesystem's name limit.",
        "Inspect the incomplete directory and the system message. For a \
         long page name, shorten the module name and its uses. Check \
         available space for a short write. Retry in a new directory.";

    DOC_READ: "CLI030", "cli.doc-read", Io,
        "The doc command could not inspect or read a generated page.",
        "After writing the pages the command checks the files and reads \
         their UTF-8 text to verify generated links.",
        "Check the path and system message. Keep the output directory \
         readable and its contents unchanged through verification. Retry \
         in a new directory.";

    DOC_PAGE: "CLI031", "cli.doc-page", Io,
        "A generated link points to a path that is not a regular file.",
        "The doc command verifies links against the pages it wrote. Each \
         page must still be a regular file at its original path.",
        "Inspect the reported path in the incomplete directory. Generate \
         the pages again in a new directory and wait for the command to \
         finish before changing its contents.";

    DOC_ANCHOR: "CLI032", "cli.doc-anchor", Check,
        "A generated link has no unique anchor in its page.",
        "Each generated link needs exactly one matching anchor in the \
         written Markdown. An anchor in the original documentation can \
         repeat one supplied by the generator.",
        "Inspect the named page and anchor. Rename any matching anchor in \
         the source prose and update links to it. Keep the pages unchanged \
         during generation and retry in a new directory.";

    DOC_DEFECT: "CLI033", "cli.doc.defect", Defect,
        "The documentation generator produced an invalid destination.",
        "Generated page names and anchors follow fixed spelling rules. \
         The generator must assign each destination only once.",
        "Report the diagnostic, Fipe version and a small example with its \
         imports that produces this destination.";

    TEST_HOST: "CLI034", "cli.test-host", Usage,
        "The test host is not recognized.",
        "The --host option selects who answers host calls while running \
         an example. The separate --host-profile option selects sources \
         for checking.",
        "Use --host none to refuse host calls or --host standard to run \
         with a fresh working directory for each test.";

    TEST_FENCE: "CLI035", "cli.test-fence", Syntax,
        "A documentation test has no closing fence.",
        "An example marked fipe test must end with a fence of the same \
         character at least as long as the opening fence.",
        "Add the closing backticks or tildes on their own documentation \
         line after the last line of the example.";

    TEST_EXPRESSION: "CLI036", "cli.test-expression", Check,
        "A documentation test has no final expression.",
        "An empty example or one ending with a declaration or binding \
         leaves no test result.",
        "End the example with a check of the expected result, for example \
         answer == 42 after binding answer.";

    TEST_FALSE: "CLI037", "cli.test-false", Check,
        "A documentation test returned False.",
        "Only the built-in Bool value True passes. The final condition \
         evaluated to False.",
        "Compare the example's inputs and expected result with the \
         documented behavior. Correct the implementation or the \
         expectation that disagrees with it.";

    TEST_VALUE: "CLI038", "cli.test-value", Check,
        "A documentation test returned a value of another type.",
        "The final expression must return the built-in Bool. Printed \
         output and a user-defined value named True do not count.",
        "Compare the actual result with the expected value, for example \
         (double 3) == 6. For an illustrative example only, use a fipe \
         fence without the test marker.";

    TEST_CREATE: "CLI039", "cli.test-create", Io,
        "The test host could not create a case directory.",
        "With --host standard each test needs a fresh working directory \
         under the system temporary directory.",
        "Check the system message and temporary directory setting. \
         Choose an existing parent where you can create directories.";

    TEST_DIRECTORY: "CLI040", "cli.test-directory", Io,
        "The test host could not resolve its case directory.",
        "The standard test host needs the full path of the new directory \
         to set up file operations for this example.",
        "Check the system message. Keep the temporary directory and its \
         parent available throughout the test run.";

    TEST_REMOVE: "CLI041", "cli.test-remove", Io,
        "The test host could not remove a case directory.",
        "After running an example the standard test host removes the \
         working directory and its contents. A cleanup problem leaves \
         the test result unchanged.",
        "Inspect the path and system message. Check for files still in \
         use, then remove any remaining temporary files when finished.";

    TEST_DEFECT: "CLI042", "cli.test.defect", Defect,
        "The documentation test runner lost track of a source.",
        "The runner retains the original files and maps each example \
         back to its documentation. All runtime sources must already be \
         loaded and every reported span must belong to a known source.",
        "Report the diagnostic, Fipe version and a small example with its \
         imports. Keep the original indentation and line endings.";

    FORMAT_GENERATE_ARGS: "CLI043", "cli.format-generate-args", Usage,
        "The formatter can only generate settings in a separate call.",
        "Generating fipefmt.yaml takes no source files or other options.",
        "Run fipe fmt --generate-config by itself. Then run fipe fmt with \
         the source paths and any explicit settings.";

    FORMAT_STDIN: "CLI044", "cli.format-stdin", Usage,
        "The formatter needs a file path in place of the single dash.",
        "The fmt command reads regular files. A single dash does not \
         select standard input, even after --.",
        "Save the source to a file and pass its path. For a file named -, \
         use fipe fmt ./-.";

    FORMAT_SETTING: "CLI045", "cli.format-setting", Usage,
        "The formatter has no setting with this name.",
        "Only docs, signature, fields, body, pipes and width select \
         layouts. Names must match exactly.",
        "Check the name and spelling. Use --width=80 on the command line \
         or width: 80 in fipefmt.yaml. Give flags such as --check \
         separately without an equals sign.";

    FORMAT_WIDTH: "CLI046", "cli.format-width", Usage,
        "The format width must be an integer from 1 through 4096.",
        "The formatter uses this width to fit columns. A settings file \
         must use an integer value, without quotes.",
        "Choose a width in range, for example --width=80 or width: 80 in \
         fipefmt.yaml. Correct a bad file setting even when overriding it.";

    FORMAT_DOCS: "CLI047", "cli.format-docs", Usage,
        "The parameter documentation style is not recognized.",
        "The docs setting controls the placement of parameter \
         descriptions.",
        "Choose preserve, entries, staircase, staircase-named or beside. \
         For example, use --docs=entries or docs: entries in fipefmt.yaml.";

    FORMAT_SIGNATURE: "CLI048", "cli.format-signature", Usage,
        "The signature style is not recognized.",
        "The signature setting controls the placement of types and \
         arguments.",
        "Choose preserve, shared, compact, aligned or aligned-arrow. For \
         example, use --signature=shared or signature: shared in \
         fipefmt.yaml.";

    FORMAT_FIELDS: "CLI049", "cli.format-fields", Usage,
        "The field style is not recognized.",
        "The fields setting controls alignment within a group of fields.",
        "Choose preserve, value-start, name-end or value-end. For example, \
         use --fields=value-end or fields: value-end in fipefmt.yaml.";

    FORMAT_BODY: "CLI050", "cli.format-body", Usage,
        "The body style is not recognized.",
        "The body setting controls the layout of existing blocks and arm \
         bodies.",
        "Choose preserve, compact or expanded. For example, use \
         --body=expanded or body: expanded in fipefmt.yaml.";

    FORMAT_PIPES: "CLI051", "cli.format-pipes", Usage,
        "The pipe style is not recognized.",
        "The pipes setting controls the placement of pipe operators.",
        "Choose preserve, inline, aligned or indented. For example, use \
         --pipes=indented or pipes: indented in fipefmt.yaml.";

    FORMAT_DIRECTORY: "CLI052", "cli.format-directory", Io,
        "The formatter could not determine where to look for settings.",
        "The search for fipefmt.yaml starts from the input's directory. A \
         relative path also needs a current directory.",
        "Check the path and system message. Use an accessible directory \
         and check each directory link along the path.";

    FORMAT_READ_CONFIG: "CLI053", "cli.format-read-config", Io,
        "The formatter could not read its settings file.",
        "The nearest fipefmt.yaml must be readable UTF-8 text. A link with \
         a missing target still counts as a settings file.",
        "Check the reported path, any link target and the system message. \
         Restore a readable UTF-8 file or move the unused settings aside.";

    FORMAT_YAML: "CLI054", "cli.format-yaml", Syntax,
        "The formatter could not read the YAML in fipefmt.yaml.",
        "Settings must form a YAML document with each mapping key used \
         only once. The YAML reader reports where it found the problem.",
        "Check the reported location, indentation and closing brackets. \
         For a repeated key, keep one line with the intended value.";

    FORMAT_MAPPING: "CLI055", "cli.format-mapping", Usage,
        "The settings file must contain one YAML mapping.",
        "Empty input, a list or several documents cannot supply a single \
         set of formatter settings.",
        "Use one mapping with a line for each setting, for example width: \
         80. To take all defaults, use {} as the whole file.";

    FORMAT_KEY: "CLI056", "cli.format-key", Usage,
        "A formatter setting name must be a string.",
        "Each key in fipefmt.yaml names a formatter setting. A number or \
         another YAML type cannot name one.",
        "Use docs, signature, fields, body, pipes or width as the key. For \
         example, write body: compact on its own line.";

    FORMAT_STYLE_TYPE: "CLI057", "cli.format-style-type", Usage,
        "The settings file has a style value of the wrong type.",
        "Only width takes an integer. Every other formatter setting \
         expects one style name as a YAML string.",
        "Use a style name on the same line as the setting, for example \
         body: compact. For the line width use width: 80.";

    FORMAT_LAYOUT: "CLI058", "cli.format-layout", Refused,
        "The proposed layout did not parse.",
        "The original source parses, but a change of spacing or line \
         endings can alter how a later pass reads it.",
        "Keep the original. Try preserve for the affected layout, for \
         example --body=preserve. If the formatter still refuses, report \
         the source, settings and original line endings.";

    FORMAT_MEANING: "CLI059", "cli.format-meaning", Refused,
        "Formatting would change how the file is read.",
        "The formatter checks the proposed text against the original \
         tokens and, for active layouts, the parsed code and comments.",
        "Keep the original. Check for mixed line endings inside quoted \
         text and around it. Try preserve for the affected layout. If the \
         problem remains, report the source and settings.";

    FORMAT_TOKENS: "CLI060", "cli.format-tokens", Refused,
        "Formatting would change the text of a code token.",
        "After placing documentation and restoring line endings, the \
         formatter compares the spelling and value of each code token with \
         the original. Line endings can be part of a quoted value.",
        "Keep the original. Check for mixed line endings. Adjust line \
         endings outside literals only if that preserves their contents, \
         or report the source and settings.";

    FORMAT_DOC_LAYOUT: "CLI061", "cli.format-doc-layout", Refused,
        "The proposed documentation layout did not parse.",
        "The original source parses, but the formatter could not read a \
         version prepared for documentation placement.",
        "Try --docs=preserve to leave the descriptions in place. If \
         needed, report the original source and settings including the \
         line endings.";

    FORMAT_DOC_MEANING: "CLI062", "cli.format-doc-meaning", Refused,
        "Moving documentation would change the file's meaning.",
        "The formatter checks that edits keep the code, comments and \
         documentation, including which parameter each description belongs \
         to.",
        "Try --docs=preserve. Check the placement of parameter names, \
         comments and examples, and report the original source and \
         settings if the intended layout is refused.";

    FORMAT_OVERLAP: "CLI063", "cli.format-overlap", Refused,
        "The formatter could not combine documentation edits.",
        "Several proposed edits need the same source text, and the \
         formatter cannot place all of them together.",
        "Use --docs=preserve to keep existing placements. Report the \
         original source and settings, including the surrounding \
         definitions.";

    FORMAT_CREATE_CONFIG: "CLI064", "cli.format-create-config", Io,
        "The formatter could not create fipefmt.yaml.",
        "Generating settings creates a new file in the current directory. \
         An existing file, directory or link at this name is left alone.",
        "Check the directory and system message. Keep any existing \
         settings. For a sample, run fipe fmt --generate-config in a \
         writable directory with no fipefmt.yaml.";

    FORMAT_WRITE_CONFIG: "CLI065", "cli.format-write-config", Io,
        "The formatter could not finish writing fipefmt.yaml.",
        "The command created the file and left it in place. It may be \
         empty or contain only the beginning of the settings.",
        "Inspect the file and check the system message, available space \
         and file size limit. Move the incomplete file aside before \
         repeating fipe fmt --generate-config.";

    FORMAT_METADATA: "CLI066", "cli.format-metadata", Io,
        "The formatter could not inspect the input path.",
        "Before reading the source, the formatter checks the file type at \
         the supplied path.",
        "Check the path and system message. Supply an existing file and \
         make sure its parent directories can be searched.";

    FORMAT_FILE: "CLI067", "cli.format-file", Io,
        "The formatter requires a regular file.",
        "The command may replace the input in its directory. It refuses a \
         directory, a symbolic link or any other special file, even in \
         check mode.",
        "Name the regular file directly. For a link, first check its \
         target and use the target path if that is the file you intend to \
         format.";

    FORMAT_READ: "CLI068", "cli.format-read", Io,
        "The formatter could not read the source as UTF-8 text.",
        "Formatting requires the complete source file in UTF-8.",
        "Check the path and system message. Make the source readable and \
         save a copy in UTF-8 if the original uses another encoding.";

    FORMAT_DIFF: "CLI069", "cli.format-diff", Check,
        "The file differs from the selected formatting.",
        "In check mode the formatter compares the file with the result of \
         applying the selected settings and leaves the file unchanged.",
        "Review the settings and run the same command without --check to \
         apply the layout. Repeat the check to confirm the result.";

    FORMAT_READONLY: "CLI070", "cli.format-readonly", Io,
        "A file that needs formatting is read-only.",
        "The formatter will only replace a writable file. A file already \
         in the selected layout needs no write.",
        "Use --check to compare without writing. To apply the layout, use \
         a writable copy or make the intended file writable.";

    FORMAT_CREATE_TEMP: "CLI071", "cli.format-create-temp", Io,
        "The formatter could not create a temporary file.",
        "To replace an input the formatter first creates a new file in the \
         input's directory.",
        "Check the system message, available space and whether you can \
         create files in this directory. Use --check to compare without \
         writing.";

    FORMAT_TEMP_NAMES: "CLI072", "cli.format-temp-names", Io,
        "All temporary file names tried by the formatter are in use.",
        "The formatter tries 32 names in the input's directory and leaves \
         existing entries alone.",
        "Check the directory for files left by earlier runs. Keep files in \
         use and move aside only those you have identified as unused. Then \
         repeat the command.";

    FORMAT_WRITE_TEMP: "CLI073", "cli.format-write-temp", Io,
        "The formatter could not finish writing the temporary file.",
        "The formatter writes the new text beside the input before \
         replacing it. This write stopped before replacement.",
        "Check the system message, available space and file size limit. \
         Inspect the directory for a leftover temporary file before trying \
         again.";

    FORMAT_MODE: "CLI074", "cli.format-mode", Io,
        "The formatter could not copy the input file's mode.",
        "Before replacement the formatter sets the temporary file's \
         mode to match the input file.",
        "Check the system message. Use a copy on a filesystem where \
         you can set the required mode.";

    FORMAT_REREAD: "CLI075", "cli.format-reread", Io,
        "The formatter could not read the input again before replacement.",
        "The formatter compares the current file with the source it \
         formatted. It cannot make this comparison if the file disappears \
         or becomes unreadable.",
        "Check the path and system message. Make sure the intended file is \
         still there and readable, then repeat the command.";

    FORMAT_CHANGED: "CLI076", "cli.format-changed", Io,
        "The source changed while it was being formatted.",
        "The file now contains different bytes from those the formatter \
         read. The formatter leaves the current contents in place.",
        "Review the current file. Finish any other edits and repeat the \
         command on the version you want to format.";

    FORMAT_REPLACE: "CLI077", "cli.format-replace", Io,
        "The formatter could not replace the input file.",
        "After comparing the original bytes, the formatter renames the \
         completed temporary file to the input path. The system refused \
         that step.",
        "Inspect the input and system message. Check that you can replace \
         this file in its directory and close any program preventing \
         replacement. Then repeat the command.";

    DAP_ARGUMENT: "CLI078", "cli.dap.argument", Usage,
        "The debug adapter received an unexpected command argument.",
        "fipe-dap reads launch settings from the client over standard \
         input. Only help and version requests take a command argument.",
        "Start fipe-dap with no arguments for a session. For command \
         information run fipe-dap --help or fipe-dap --version alone.";

    DAP_READ: "CLI079", "cli.dap.read", Io,
        "The debug adapter could not read a protocol message.",
        "An input operation ended with a system error before the adapter \
         could finish reading or discarding a message.",
        "Check the input stream and the system message. Start a new session \
         with the client writing requests to the adapter's standard input.";

    DAP_WRITE: "CLI080", "cli.dap.write", Io,
        "The debug adapter could not finish writing a protocol message.",
        "Responses and events share one output stream. The client may have \
         received only part of the message.",
        "Check the output stream and the system message. Keep the client \
         reading until the session ends. Check any program effects before \
         starting another run.";

    DAP_HEADER_LINE: "CLI081", "cli.dap.header-line", Limit,
        "A debugger header line exceeds 8192 bytes.",
        "The adapter counts every byte on a header line, including its line \
         ending. A longer line ends the session.",
        "Shorten the line to at most 8192 bytes including LF or CRLF. Start \
         a new session and send the corrected headers.";

    DAP_HEADERS: "CLI082", "cli.dap.headers", Limit,
        "A debugger header section exceeds 32768 bytes.",
        "The adapter counts all header lines, their line endings, blank \
         lines between messages and the empty line before the body.",
        "Start a new session. Send only the needed headers and one empty \
         line before each body. Keep their combined length within 32768 \
         bytes.";

    DAP_HEADER_TEXT: "CLI083", "cli.dap.header-text", Syntax,
        "A debugger header is not UTF-8 text.",
        "The adapter reads each header line as UTF-8 before looking for the \
         body length.",
        "Start a new session. Write the headers as ASCII text and separate \
         each body from its headers with an empty line. Check the preceding \
         body's byte count.";

    DAP_MISSING_LENGTH: "CLI084", "cli.dap.missing-length", Syntax,
        "A debugger message lacks a Content-Length header.",
        "The adapter needs the number of bytes in the body to find the next \
         message.",
        "Write Content-Length followed by a colon, a space and the JSON \
         byte count. End the headers with an empty line. Restart the \
         session if the body was already sent.";

    DAP_LENGTH: "CLI085", "cli.dap.length", Syntax,
        "A debugger message has an unreadable Content-Length.",
        "The last Content-Length header must give a whole number of bytes \
         that fits the adapter's size counter.",
        "Send one Content-Length header with the UTF-8 byte count in \
         decimal digits. Restart the session if the body was already sent.";

    DAP_BODY_SIZE: "CLI086", "cli.dap.body-size", Limit,
        "A debugger message body exceeds 16 MiB.",
        "The adapter skips an incoming body longer than 16777216 bytes \
         before reading another message.",
        "Reduce the request size. Use file paths for program and trace and \
         request only the breakpoints you need. Count the encoded JSON \
         bytes.";

    DAP_JSON: "CLI087", "cli.dap.json", Syntax,
        "The debug adapter could not read the JSON body.",
        "Each body must contain one complete JSON value encoded as UTF-8. \
         An incorrect byte count can cut a value short or include part of \
         the next message.",
        "Check the JSON at the reported position. Compute Content-Length \
         from the encoded bytes. Restart the session if the count put the \
         next header inside this body.";

    DAP_REQUEST: "CLI088", "cli.dap.request", Usage,
        "The debug adapter expected a request object.",
        "The adapter reads JSON objects whose type field is the string \
         request.",
        "Send a request with type set to request, a sequence number in seq \
         and a command name in command.";

    DAP_COMMAND: "CLI089", "cli.dap.command", Usage,
        "A debugger request needs a command name.",
        "The command field selects the operation. An absent field or a \
         value of another type cannot select it.",
        "Set command to a supported string, for example threads to list the \
         program thread.";

    DAP_UNSUPPORTED: "CLI090", "cli.dap.unsupported", Usage,
        "The debug adapter does not support this request.",
        "The adapter implements a subset of the Debug Adapter Protocol. \
         Command names are case sensitive.",
        "Check the spelling and the supported requests in the adapter \
         guide. Read the capabilities returned by initialize before using \
         optional requests.";

    DAP_LAUNCH: "CLI091", "cli.dap.launch", Usage,
        "This debugger request needs a launched program.",
        "The adapter has no current program before a successful launch or \
         after disconnect.",
        "Send a launch request with the program path. Check its response \
         and resolve any launch diagnostic before repeating the request.";

    DAP_NOT_RUNNING: "CLI092", "cli.dap.not-running", Usage,
        "Only a running program can be paused.",
        "A launch waits for configurationDone. A stop or the end of a run \
         also leaves no execution to pause.",
        "Wait for the run to start. Inspect an existing stop directly or \
         resume it before asking for a later pause.";

    DAP_NOT_STOPPED: "CLI093", "cli.dap.not-stopped", Usage,
        "The debug adapter has no stop to resume.",
        "Continue and step requests require a stop. A run waiting for \
         configurationDone, still running or already ended has none.",
        "Send configurationDone when setup is complete. Wait for a stopped \
         event before resuming. Launch again to start a new run after \
         termination.";

    DAP_FRAME_ID: "CLI094", "cli.dap.frame-id", Usage,
        "The frameId field must name a frame by number.",
        "The scopes request requires a nonnegative integer frameId. The \
         evaluate request also checks this field when given a non-null \
         value.",
        "At a stop, copy the id of the desired frame from stackTrace into \
         frameId. For evaluate, omit frameId to use the top frame.";

    DAP_FRAME: "CLI095", "cli.dap.frame", Usage,
        "The selected frame is absent from this stack.",
        "A frame number is an index into the current stack, starting at \
         zero. The stack can change after resuming.",
        "Request stackTrace at the current stop. Copy an id from \
         stackFrames and inspect the frame before resuming.";

    DAP_VARIABLES: "CLI096", "cli.dap.variables", Usage,
        "The adapter has no variables for this reference.",
        "A positive variablesReference identifies a group of values \
         available for inspection. A zero reference has no children.",
        "At a stop, request scopes for a frame. Use a positive \
         variablesReference from that response or from a value at the same \
         stop.";

    DAP_EXPRESSION: "CLI097", "cli.dap.expression", Usage,
        "The debugger evaluates a single name.",
        "The evaluate request reads a binding. It accepts a letter or \
         underscore followed by letters, digits or underscores.",
        "Copy one name from the frame's locals, captures or globals. \
         Inspect a value's children with variables.";

    DAP_UNBOUND: "CLI098", "cli.dap.unbound", Name,
        "The selected frame has no binding with this name.",
        "The debugger looks through the frame's locals, its captures and \
         the module values stored so far.",
        "Check the name and frameId against scopes and variables. If a \
         binding has yet to run, stop after its value has been stored.";

    DAP_NO_FAULT: "CLI099", "cli.dap.no-fault", Usage,
        "The current run has no fault to inspect.",
        "The exceptionInfo request describes the fault that stopped this \
         run. An entry, step, pause or breakpoint has no such detail.",
        "Request exceptionInfo after a stopped event whose reason is \
         exception, before continuing or ending the run.";

    DAP_SOURCE: "CLI100", "cli.dap.source", Usage,
        "This sourceReference has no text in the current launch.",
        "The adapter issues positive references for frame sources with no \
         file. References from an earlier launch expire when another launch \
         succeeds.",
        "Copy sourceReference from the current stack frame into the source \
         request. Open a local source directly using its path.";

    DAP_SOURCE_LIMIT: "CLI101", "cli.dap.source-limit", Limit,
        "The debugger session has used all its source references.",
        "A source reference is a positive 31-bit number. The adapter keeps \
         old numbers out of later launches so an old request cannot return \
         a different text.",
        "Start a new adapter session, launch the program again and request \
         its stack. Check any program effects before repeating a run.";

    DAP_BREAK_SOURCE: "CLI102", "cli.dap.break-source", Usage,
        "The breakpoint path does not name a source of this program.",
        "The adapter sets breakpoints by the paths of files loaded for this \
         launch.",
        "Use the entry path or the path of an imported file from the same \
         launch. For a stack frame with a path, copy that path exactly.";

    DAP_BREAK_LINE: "CLI103", "cli.dap.break-line", Usage,
        "No executable node starts on the selected source line.",
        "A line breakpoint needs a node starting on that line. A comment or \
         blank line has none. Source lines in the message count from one.",
        "Choose a line where an expression starts. If linesStartAt1 is \
         false, subtract one from the source line when sending the request.";

    DAP_BREAK_COLUMN: "CLI104", "cli.dap.break-column", Usage,
        "The selected position has no pipe mark.",
        "A column breakpoint must name a character of a pipe mark. Source \
         lines and columns in the message count from one.",
        "Request breakpointLocations for the file and line. Use a returned \
         line and column together, or omit the column to set a line \
         breakpoint.";

    DAP_BUDGET: "CLI105", "cli.dap.budget", Usage,
        "The debugger budget must be a nonnegative integer.",
        "The budget field counts VM units as a JSON integer from 0 through \
         18446744073709551615. A string or a decimal fraction cannot set \
         the count.",
        "Use an integer such as 1000000 for budget. Omit the field to run \
         without a budget.";

    DAP_SOURCES: "CLI106", "cli.dap.sources", Usage,
        "The debugger does not recognize this source selection.",
        "The hostProfile field selects which declarations and library the \
         program can use. The spelling must match a supported name.",
        "Choose legacy for the default host declarations, standard for the \
         portable library or none for its pure subset. Omit hostProfile \
         when supplying a host directory.";

    DAP_HOST_SOURCES: "CLI107", "cli.dap.host-sources", Usage,
        "The launch selects both a host directory and a source profile.",
        "The host field supplies custom declarations for the default legacy \
         launch. Even an explicit legacy selection in hostProfile conflicts \
         with it.",
        "Keep host and omit hostProfile to use the directory. Keep only \
         hostProfile to select the corresponding built-in sources.";

    DAP_PROGRAM: "CLI108", "cli.dap.program", Usage,
        "The launch request needs a program path.",
        "The program field identifies the entry file. A missing field or a \
         value of another type cannot name the file.",
        "Set program to the path of the Fipe entry file as a JSON string. \
         Use an absolute path if the adapter starts in a different \
         directory.";

    DAP_DEFECT: "CLI109", "cli.dap.defect", Defect,
        "The debug adapter came to a state it did not expect.",
        "A source profile that requires a library must supply it. A \
         successful check without diagnostics must provide an executable. \
         A run that went back must come to the same host calls again.",
        "Report the full diagnostic, the Fipe version and the smallest \
         program and launch settings that show the problem. After going \
         back, add the requests that led there.";

    DAP_LIST: "CLI110", "cli.dap.list", Usage,
        "A debugger launch setting needs a list.",
        "For a live launch, allowWrite and args take arrays of strings. A \
         single string cannot stand for a list.",
        "Put each intended directory or argument in its own array element. \
         Omit an unused setting or use an empty array.";

    DAP_ITEM: "CLI111", "cli.dap.item", Usage,
        "A debugger launch list contains a value of another type.",
        "Every element of allowWrite or args in a live launch must be a \
         string.",
        "Write each directory or argument as a JSON string. Quote a number \
         if the intended argument is its decimal text.";

    DAP_ALLOW_WRITE: "CLI112", "cli.dap.allow-write", Usage,
        "This source selection takes no write directories.",
        "The standard and none live launches have no write roots. A \
         nonempty allowWrite list asks for extra roots.",
        "Omit allowWrite or use an empty array. If the program needs legacy \
         file operations, check its imports and select legacy before \
         supplying the directories.";

    DAP_ARGUMENTS: "CLI113", "cli.dap.arguments", Usage,
        "A live launch with hostProfile none takes no script arguments.",
        "This selection has no host declarations to supply script \
         arguments.",
        "Omit args or use an empty array. If the program needs arguments, \
         use the source selection that provides its argument call.";

    DAP_INPUT: "CLI114", "cli.dap.input", Usage,
        "The launch input must be text.",
        "A live launch can supply a string to a final function that takes \
         text or bytes. The adapter reads the input field as a JSON string.",
        "Supply the intended text as a string. For a byte input the adapter \
         uses the UTF-8 bytes of that text. Omit input if no input is \
         intended.";

    DAP_WRITE_ROOTS: "CLI115", "cli.dap.write-roots", Io,
        "The debug adapter could not resolve a write directory.",
        "A live legacy launch resolves the working directory and each \
         additional write directory before running the program.",
        "Check the system message, cwd and every path in allowWrite. Supply \
         existing directories the adapter can reach.";

    DAP_HOST_DIRECTORY: "CLI116", "cli.dap.host-directory", Io,
        "The debug adapter could not open the host directory.",
        "A launch with host reads the named directory to find commands.fipe \
         and host module declarations.",
        "Check the directory path and the system message. Supply a readable \
         directory or omit host to use the default declarations.";

    DAP_HOST_READ: "CLI117", "cli.dap.host-read", Io,
        "The debug adapter could not read a host declaration file.",
        "A launch with host reads each selected declaration file as UTF-8 \
         text.",
        "Check the file path and system message. Supply a readable UTF-8 \
         file in the host directory.";

    DAP_TRACE_READ: "CLI118", "cli.dap.trace-read", Io,
        "The debug adapter could not read the replay trace.",
        "A launch with trace reads the entire trace file as UTF-8 text \
         before starting replay.",
        "Check the trace path and system message. Supply a readable UTF-8 \
         trace for this program. For a live run omit trace.";

    DAP_TRACE_REPLY: "CLI119", "cli.dap.trace-reply", Syntax,
        "A call in the debugger trace has no reply separator.",
        "A line starting with call and a space must separate the recorded \
         call from its reply with a space, an arrow and a space.",
        "Check the numbered trace line. Copy the complete call and reply \
         from the recording, including a space on each side of ->.";
}
