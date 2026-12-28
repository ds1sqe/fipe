catalogue! {
    WRONG_REQUEST: "REP001", "repl.wrong-request", Usage,
        "The reply does not match a pending file request or host call.",
        "Each request belongs to one REPL. A file reply needs its exact \
         path and request ID. A host call needs its own ID, which remains \
         current while the call is parked.",
        "Check the pending output. For File, pass its ID and path to \
         file. For Call or Parked, answer that ID when ready. Discard \
         replies for earlier requests.";

    WRONG_CONTINUATION: "REP002", "repl.wrong-continuation", Usage,
        "The continuation does not match a pending REPL boundary.",
        "Each Start, End or Reset has its own continuation. Resuming it \
         once completes that boundary, even when the next boundary is \
         for the same run.",
        "Handle the pending boundary in the same REPL and pass its \
         resume ID to resume. If no boundary is pending, wait for one.";

    BUSY: "REP003", "repl.busy", Usage,
        "The REPL still has work pending.",
        "Host replacement waits for requests, boundaries and replay to \
         finish. Closing also waits for a pending End or Reset.",
        "Process the remaining outputs in order. Answer requests and \
         acknowledge boundaries after their host actions. Then retry \
         the operation if the session is still open.";

    CLOSED: "REP004", "repl.closed", Usage,
        "The REPL has already exited.",
        "Exit ends the session. It can no longer take a replacement host.",
        "Create a new REPL and load the host there.";

    UNKNOWN_COMMAND: "REP005", "repl.unknown-command", Usage,
        "The REPL has no command by that name.",
        "A colon starts a command. The command name must also match \
         exactly when requesting help for a command.",
        "Use :help for the list, then enter a command such as :t 42 \
         or request its help with :help :t.";

    EXTRA_ARGUMENT: "REP006", "repl.extra-argument", Usage,
        "This REPL command takes no argument.",
        "The :ast command shows the last parsed entry. The :q command \
         closes the session. Neither accepts text after its name.",
        "Enter :ast or :q alone. To inspect new source, submit it as \
         an entry before using :ast.";

    NO_ACCEPTED_LINE: "REP007", "repl.no-accepted-line", Usage,
        "There is no accepted line for this command.",
        "Without an argument, :r, :t, :ir and :mir need an accepted \
         entry in the current session. A withdrawn line cannot serve \
         as that entry.",
        "Submit a line such as 1 + 2 followed by a blank line, or give \
         the command a line directly, for example :t 1 + 2.";

    NO_PARSED_LINE: "REP008", "repl.no-parsed-line", Usage,
        "There is no parsed line for :ast.",
        "The syntax tree comes from a parsed entry in the session. \
         A query alone does not set it.",
        "Submit an entry such as 1 + 2 followed by a blank line. Then \
         enter :ast.";

    LOAD_PATH: "REP009", "repl.load-path", Usage,
        "The :load command needs a file stem or path.",
        "The REPL uses the argument to find a .fipe file and derive \
         the module name.",
        "Give the file after :load, for example :load shapes or \
         :load examples/shapes.fipe.";

    HELP_ARGUMENT: "REP010", "repl.help-argument", Usage,
        "The argument to :help is neither a name nor a single command.",
        "Help takes a name, possibly qualified with dots, or a command \
         name beginning with a colon. An expression can be queried \
         with :t.",
        "Use :help for the list, :help len for a name, :help :t for a \
         command or :t 1 + 2 for an expression.";

    MODULE_NAME: "REP011", "repl.module-name", Name,
        "The file name supplies no module name.",
        "After removing the directory and the optional .fipe suffix, \
         :load looks for an ASCII letter or underscore to start the name.",
        "Choose a file with a name such as shapes.fipe. Include the \
         file name if you supplied only the directory.";

    HOST_MODULE: "REP012", "repl.host-module", Name,
        "The file name gives a module reserved by :load.",
        "The :load command sets aside fs, sys, cli, text and config \
         for host modules, even before a host is loaded.",
        "Give the file another module name and update its uses. To \
         use a host module, load its declarations and use its name.";

    WITHDRAWN_LOAD: "REP013", "repl.withdrawn-load", Name,
        "A file from a withdrawn line is no longer loaded.",
        "The REPL forgets files added by a withdrawn line. The driver \
         supplied no text for a later request for this name. The \
         diagnostic shows control characters in the path as escapes.",
        "Check the file, then repeat your original line or :load \
         command with its original path. If use book loaded book/fs.fipe \
         as book.fs, repeat use book. A direct :load derives a top-level \
         name from the file name and reserves fs even without a host.";

    HOST_NUL: "REP014", "repl.host-nul", Usage,
        "The host directory contains a NUL character.",
        "A host directory must be a path without NUL before the REPL \
         can request declaration files in it.",
        "Give :host or host_directory a directory path without NUL. \
         Omit any string terminator from the path.";

    HOST_FILE: "REP015", "repl.host-file", Io,
        "A host declaration file is missing or unreadable.",
        "Loading a directory requests commands, fs, sys, cli, text and \
         config in that order as .fipe files. A reply of None stops \
         the load and leaves the current host in place.",
        "Check the requested path. Supply readable UTF-8 text for each \
         file in the directory and try loading the host again.";

    FILE_READ: "REP016", "repl.file-read", Io,
        "The REPL could not read a requested file as text.",
        "Loading a module or host declaration requires a readable file \
         at the requested path. Its entire contents must be UTF-8.",
        "Check the path and working directory. Make sure the file is \
         readable and saved as UTF-8, then retry the command or entry.";

    INPUT_READ: "REP017", "repl.input-read", Io,
        "The REPL could not read standard input.",
        "An input error ends the session. The REPL discards unfinished \
         input and closes the session before exiting.",
        "Check the terminal or input stream. Start another session with \
         readable input and account for any effects already performed.";

    OPTION: "REP018", "repl.option", Usage,
        "The standalone REPL does not recognize this argument.",
        "The fipe-repl command takes options and their values. It reads \
         commands and source from standard input.",
        "Check the option spelling in the usage line. To load a file, \
         start the REPL and enter :load followed by its path.";

    MISSING_VALUE: "REP019", "repl.missing-value", Usage,
        "A standalone REPL option has no value.",
        "The --cwd and --host options each take one directory. The \
         --budget and --compile-budget options each take one number.",
        "Place the value immediately after the reported option. Quote \
         a directory with spaces so it is passed as one argument.";

    BUDGET: "REP020", "repl.budget", Usage,
        "A standalone REPL budget is not an unsigned 64-bit integer.",
        "The --budget and --compile-budget options take decimal whole \
         numbers from 0 through 18446744073709551615.",
        "Use decimal digits without spaces or separators, for example \
         --budget 1000000. Omit the option to use the default.";

    DIRECTORY: "REP021", "repl.directory", Io,
        "The standalone REPL could not change its working directory.",
        "Each --cwd takes effect as the options are read. A relative \
         path starts in the working directory at that point.",
        "Check that the path names a directory you can enter. Use an \
         absolute path if an earlier --cwd changed the starting point.";

    MEMORY: "REP022", "repl.memory", Limit,
        "The Linux REPL ran out of memory.",
        "The Linux REPL without the Rust standard library asks the \
         system for memory as it needs it. It exits with status 3 if \
         the system cannot supply a requested region.",
        "Check the memory available to the process, including any \
         process limits. Start a new session with enough memory for \
         the REPL and the intended source.";

    UNDO: "REP023", "repl.undo", Usage,
        "The :undo command cannot take back that many lines.",
        "The argument is a count of 1 or more. The REPL keeps the last \
         20 accepted lines of the current session. A refused or failed \
         line is already gone, and after :host there are none to take \
         back.",
        "Ask for at most the number the message gives, for example \
         :undo or :undo 2.";
}
