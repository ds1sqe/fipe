"""Print the line and path of the first inline module with a cfg mentioning test."""

import re
import sys
from pathlib import Path


# Hide strings and comments so their words and brackets cannot affect an attribute.
LITERAL_OR_COMMENT = re.compile(
    r'//[^\n]*|/\*|\b[bc]?r(?P<hashes>#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*"|'
    r"'(?:\\.|[^'\\\n])'",
    re.DOTALL,
)
BLOCK_DELIMITER = re.compile(r"/\*|\*/")
ATTRIBUTE = re.compile(r"\s*#\s*\[")
BRACKET = re.compile(r"[][]")
CFG = re.compile(r"\s*cfg\s*\(")
TEST = re.compile(r"\btest\b")
MODULE = re.compile(r"\s*(?:pub\b\s*(?:\([^)]*\)\s*)?)?mod\s+(?:r#)?\w+\s*\{")


def mask_literals_and_comments(source):
    parts = []
    pos = 0
    while match := LITERAL_OR_COMMENT.search(source, pos):
        parts.append(source[pos:match.start()])
        pos = match.end()
        if match[0] == "/*":
            depth = 1
            for delimiter in BLOCK_DELIMITER.finditer(source, pos):
                depth += 1 if delimiter[0] == "/*" else -1
                if depth == 0:
                    pos = delimiter.end()
                    break
            else:
                pos = len(source)
        # Comments act as whitespace. Keep a placeholder for literal tokens.
        parts.append(" " if match[0].startswith("/") else '""')
        parts.append("\n" * source.count("\n", match.start(), pos))
    parts.append(source[pos:])
    return "".join(parts)


def inline_line(source):
    if "test" not in source:
        return
    code = mask_literals_and_comments(source)
    pos = 0
    while attr := ATTRIBUTE.search(code, pos):
        gated = False
        while attr:
            depth = 1
            for bracket in BRACKET.finditer(code, attr.end()):
                depth += 1 if bracket[0] == "[" else -1
                if depth == 0:
                    break
            else:
                return
            body = code[attr.end():bracket.start()]
            if CFG.match(body) and TEST.search(body):
                gated = True
            pos = bracket.end()
            attr = ATTRIBUTE.match(code, pos)
        if gated and (module := MODULE.match(code, pos)):
            return 1 + code.count("\n", 0, module.end())


for filename in sys.argv[1:]:
    line = inline_line(Path(filename).read_text(encoding="utf-8"))
    if line:
        print(line, filename)
