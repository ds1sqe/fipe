catalogue! {
    INVALID_TOKEN_STREAM: "SYN001", "syntax.invalid-token-stream", Syntax,
        "The parser received an invalid token stream.",
        "Tokens and comments need ordered, non-overlapping spans, \
         documentation needs matching source maps, and the stream must end \
         with one zero-width EOF token.",
        "Pass the lexer output for the same source directly to the parser. \
         If constructing tokens, check their widths and append the EOF \
         token.";

    EXPECTED: "SYN002", "syntax.expected", Syntax,
        "A required part of the input is missing or out of place.",
        "The parser expected the item named in the diagnostic at this \
         position. An incomplete expression or an unmatched delimiter can \
         cause this at the next token or end of input.",
        "Check the preceding tokens and supply the missing item. For \
         example, complete x = with an expression such as x = 1.";

    OPERATOR_IN_ARGUMENTS: "SYN003", "syntax.operator-in-arguments", Syntax,
        "An operator follows a space-separated argument.",
        "A space-separated call takes individual operands. Without grouping, \
         the operator could apply to the argument or to the result of the \
         call.",
        "Write f (x + 1) to add before calling f, or (f x) + 1 to add \
         afterwards.";

    APPLICATION_IN_OPERATOR: "SYN004", "syntax.application-in-operator", Syntax,
        "A space-separated call needs grouping inside an operator expression.",
        "An operator takes an operand before any following space-separated \
         arguments are read.",
        "Group the call, as in n * (f x), or use an adjacent argument list, \
         as in n * f(x).";

    CHAINED_COMPARISON: "SYN005", "syntax.chained-comparison", Syntax,
        "Comparisons at the same precedence cannot be chained.",
        "Ordering operators share one precedence and equality operators \
         share another. Neither group associates left or right.",
        "For a range test, combine two comparisons with &&, as in (a < b) && \
         (b < c). Group a comparison explicitly to compare its Boolean \
         result.";

    FLAG_VALUE_MUST_TOUCH: "SYN006", "syntax.flag-value-must-touch", Syntax,
        "A flag and its attached value are separated by whitespace.",
        "An attached flag value starts with an equals sign that must touch \
         both the flag and the value.",
        "Remove the spaces around the equals sign, as in cmd -c=80.";

    ARMS_NEED_GROUP: "SYN007", "syntax.arms-need-group", Syntax,
        "An arm function needs its own group here.",
        "An ungrouped arm list can consume the commas or arrows of the \
         surrounding expression.",
        "Wrap the function in braces. For example, write [{ x => x }] for a \
         list containing one function.";

    MIXED_ARMS_AND_LINES: "SYN008", "syntax.mixed-arms-and-lines", Syntax,
        "The parser expected another arm or the end of the arm list.",
        "Each arm needs a pattern, an arrow and a body. A comma can be \
         followed by another arm or the group's closing delimiter.",
        "Complete the next arm, for example _ => 0, or close the group if \
         the list is complete. Remove extra commas. Put ordinary lines inside \
         an arm's body block.";

    INVALID_REST_PATTERN: "SYN009", "syntax.invalid-rest-pattern", Syntax,
        "The record rest pattern must come last.",
        "The .. pattern covers all remaining fields, so no other field or \
         second rest pattern can follow it.",
        "Move the single .. after all named fields, as in Point { x, .. }.";

    COMMA_BEFORE_LINE_BREAK: "SYN010", "syntax.comma-before-line-break", Syntax,
        "The parser expected a closing delimiter after the line break.",
        "After an item without a trailing comma, a line break is allowed \
         only before the matching closing delimiter.",
        "If another item follows, put one comma before the break, moving any \
         leading comma there. Otherwise supply the matching closer, as in \
         [1].";

    NESTING_LIMIT: "SYN011", "syntax.nesting-limit", Limit,
        "The input exceeds the parser's nesting limit.",
        "Nested constructs and repeated prefix operators can require too \
         many parser levels even in a short expression.",
        "Remove redundant groups or split a nested expression into bindings. \
         For example, bind y = g x before calling f y.";

    DEPTH_LIMIT: "SYN012", "syntax.depth-limit", Limit,
        "The parsed expression is too deep.",
        "Each link in a long chain of operators, calls or pipes can add a \
         level to the expression tree even without nested brackets.",
        "Bind an intermediate result on a separate line and start the next \
         part of the chain from that name.";

    BINDING_VALUE: "SYN013", "syntax.binding-value", Syntax,
        "A binding has another binding as its value.",
        "The right side of a binding cannot begin another binding at the \
         same level.",
        "Replace x = y = 1 with two lines, y = 1 followed by x = y.";

    EITHER_NOT: "SYN014", "syntax.either-not", Syntax,
        "A pipe token appears where a type is required.",
        "The lexer reads |! as a single pipe operator. In a type, either and \
         negation require separate tokens.",
        "Insert a space between the operators, as in A | !B.";

    UNATTACHED_DOC: "SYN015", "syntax.unattached-doc", Syntax,
        "A documentation comment has no eligible owner.",
        "Definition docs, including shared - name: entries, belong above a \
         definition or declaration. A doc block at the start of a file \
         documents the module.",
        "At file start, put a module doc block (even just ##) and a blank \
         line before the definition's docs. In interactive input, put docs \
         directly above the definition. Keep arm-specific docs beside a \
         parameter or directly above the arm without a blank line. Use # for \
         ordinary comments.";
}
