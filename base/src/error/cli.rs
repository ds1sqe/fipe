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
         once, even when the same value is given twice.",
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
        "The run and build commands each take one entry file. The check \
         command takes one or more files. An option value does not count as \
         a file argument.",
        "Supply the source path as a separate argument. For fipe run, put \
         it before any -- that starts the script's arguments.";

    SCRIPT_OPERAND: "CLI010", "cli.script-operand", Usage,
        "The run command has an extra file argument.",
        "The first file names the entry. The run command treats a second \
         operand before -- as another file.",
        "Keep one entry file. Put -- before the first script argument, for \
         example fipe run main.fipe -- input.csv.";

    EXTRA_SOURCE: "CLI011", "cli.extra-source", Usage,
        "The build command has more than one source file.",
        "A build takes one main file and reads the modules it imports. The \
         output path belongs to the -o option.",
        "Keep one main file and give the executable name after -o, for \
         example fipe build main.fipe -o main --runtime libfipe_native_runtime.a.";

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
}
