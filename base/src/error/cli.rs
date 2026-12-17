catalogue! {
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
         occurrences name the same directory.",
        "Keep one copy of the reported option with its intended value if it \
         takes one. Check options added by a calling script too.";

    SOURCES: "CLI008", "cli.sources", Usage,
        "The source selection is not recognized.",
        "The --host-profile option selects the sources available when \
         checking the program. Its value must match a name exactly.",
        "Choose legacy for the default host declarations, standard for the \
         portable library or none for its pure subset.";

    MISSING_SOURCE: "CLI009", "cli.missing-source", Usage,
        "The command needs a source file.",
        "The run, build, doc and test commands each take one entry file. \
         The check command takes one or more files. An option value does \
         not count as a file argument.",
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
        "The none profile takes neither script arguments nor --no-args.",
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
}
