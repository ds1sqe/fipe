catalogue! {
    UNTERMINATED_QUOTE: "LEX001", "lex.unterminated-quote", Syntax,
        "A quoted literal is missing its closing quote.",
        "A literal must end with the same quote that opened it. Only \
         single-quoted literals can contain unescaped line breaks.",
        "Add the matching quote before the line break or end of input. \
         In double quotes, write \\n for a newline in the value.";

    BAD_ESCAPE: "LEX002", "lex.bad-escape", Syntax,
        "A double-quoted literal contains an invalid escape.",
        "A backslash must start a recognized escape or join two lines. \
         A byte escape needs exactly two hexadecimal digits after \\x.",
        "Write \\\\ for a backslash, \\\" for a double quote, \\n for a \
         newline or \\x41 for the byte A.";

    INVALID_UTF8: "LEX003", "lex.invalid-utf8", Syntax,
        "The decoded string contains invalid UTF-8.",
        "Without a prefix or suffix, the bytes of a quoted literal must \
         form valid UTF-8 after escapes are decoded.",
        "Write the character directly or escape all its UTF-8 bytes. \
         For arbitrary bytes, use a byte literal such as b\"\\xFF\".";

    STRAY: "LEX004", "lex.stray", Syntax,
        "A character is invalid at this position.",
        "Fipe restricts control characters even in comments and quotes. \
         A literal zero-width space is never allowed, and a byte-order \
         mark is allowed only at the start of the file.",
        "Remove the character or replace it with a space. To keep it in \
         a string, use byte escapes in double quotes, such as \\x00 for NUL.";
}
