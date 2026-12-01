"""Find inline test modules and dependencies between root crate modules."""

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
ROOT_PATH = re.compile(r"\b(crate\s*::|(?:super\s*::\s*)+)\s*(?:(?:r#)?(\w+)|\{)")
GROUP_ITEM = re.compile(r"(::\s*)?([{},])\s*(?:r#)?(\w+)?")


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


def inline_line(code):
    if "test" not in code:
        return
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


def group_names(code, start):
    at_root = []
    for item in GROUP_ITEM.finditer(code, start):
        qualifier, delimiter, name = item.groups()
        if delimiter == "{":
            at_root.append(not qualifier and (not at_root or at_root[-1]))
        elif delimiter == "}":
            at_root.pop()
            if not at_root:
                return
            continue
        if at_root[-1] and name:
            yield name


def module_edges(path, code, modules):
    # limits/mod.rs mounts this file with #[path = "../coverage.rs"].
    if path == Path("src/coverage.rs"):
        path = Path("src/limits/coverage.rs")
    parts = path.relative_to("src").with_suffix("").parts
    owner = parts[0]
    if owner not in modules:
        return
    # Production has no inline mod blocks today. Their bodies would add depth.
    depth = len(parts) - (parts[-1] == "mod")
    for match in ROOT_PATH.finditer(code):
        prefix, name = match.groups()
        if prefix.startswith("super") and prefix.count("::") != depth:
            continue
        targets = [name] if name else group_names(code, match.end() - 1)
        for target in targets:
            if target in modules and target != owner:
                yield (owner, target), match.start()


lib = Path("src/lib.rs")
modules = set()
if lib.is_file():
    declarations = mask_literals_and_comments(lib.read_text(encoding="utf-8"))
    modules.update(re.findall(r"\bmod\s+(?:r#)?(\w+)\s*;", declarations))
seen = set()
for path in map(Path, sys.argv[1:]):
    source = path.read_text(encoding="utf-8")
    in_root = path.parts[0] == "src" and path != lib
    if not in_root and "test" not in source:
        continue
    code = mask_literals_and_comments(source)
    line = inline_line(code)
    if line:
        print(line, path)
    if in_root:
        for edge, offset in module_edges(path, code, modules):
            if edge not in seen:
                seen.add(edge)
                line = 1 + code.count("\n", 0, offset)
                print("edge", *edge, f"{path}:{line}")
