"""Check test separation and dependencies between each crate's root modules."""

import os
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
DELIMITERS = {a: re.compile(f"[{re.escape(a + b)}]") for a, b in ("[]", "{}", "()")}
CFG = re.compile(r"\s*cfg\s*\(")
TEST = re.compile(r"\btest\b")
MODULE = re.compile(r"\s*(?:pub\b\s*(?:\([^)]*\)\s*)?)?mod\s+(?:r#)?(\w+)\s*([;{])")
ROOT_PATH = re.compile(r"\b(crate\s*::|(?:super\s*::\s*)+)\s*(?:(?:r#)?(\w+)|\{)")
GROUP_ITEM = re.compile(r"(::\s*)?([{},])\s*(?:r#)?(\w+)?")


def mask_literals_and_comments(source, literals=None):
    removed = 0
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
        placeholder = " " if match[0].startswith("/") else '""'
        if literals is not None and placeholder == '""':
            literals[match.start() - removed] = match[0]
        newlines = source.count("\n", match.start(), pos)
        parts.extend((placeholder, "\n" * newlines))
        removed += pos - match.start() - len(placeholder) - newlines
    parts.append(source[pos:])
    return "".join(parts)


def closing(code, start):
    opening = code[start]
    depth = 1
    for token in DELIMITERS[opening].finditer(code, start + 1):
        depth += 1 if token[0] == opening else -1
        if depth == 0:
            return token.start()
    return len(code)


def attributes(code, attr):
    bodies = []
    while attr:
        start = attr.end()
        end = closing(code, start - 1)
        bodies.append((start, code[start:end]))
        pos = end + 1
        attr = ATTRIBUTE.match(code, pos)
    return bodies, pos


def inline_line(code):
    if "test" not in code:
        return
    pos = 0
    while attr := ATTRIBUTE.search(code, pos):
        bodies, pos = attributes(code, attr)
        if any(CFG.match(body) and TEST.search(body) for _, body in bodies):
            module = MODULE.match(code, pos)
            if module and module[2] == "{":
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


def module_edges(path, src, code, modules):
    parts = path.relative_to(src).with_suffix("").parts
    owner = parts[0]
    if owner not in modules:
        return
    # File depth misses any extra levels inside inline modules.
    depth = len(parts) - (parts[-1] == "mod")
    for match in ROOT_PATH.finditer(code):
        prefix, name = match.groups()
        if prefix.startswith("super") and prefix.count("::") != depth:
            continue
        targets = [name] if name else group_names(code, match.end() - 1)
        for target in targets:
            if target in modules and target != owner:
                yield (owner, target), match.start()


# Reduce cfg predicates with test off and every other cfg unknown.
CFG_GROUP = re.compile(r"\b(all|any|not)\s*\(([^()]*)\)")


def requires_test(body):
    cfg = CFG.match(body)
    if not cfg or not TEST.search(body):
        return False
    predicate = body[cfg.end():].rstrip().removesuffix(")").strip().rstrip(",").strip()

    def reduce_group(match):
        op, args = match.groups()
        values = [arg.strip() for arg in args.split(",") if arg.strip()]
        values = ["false" if value == "test" else value for value in values]
        if op == "not":
            return {("true",): "false", ("false",): "true"}.get(tuple(values), "?")
        decisive, identity = ("false", "true") if op == "all" else ("true", "false")
        if decisive in values:
            return decisive
        return identity if all(value == identity for value in values) else "?"

    while group := CFG_GROUP.search(predicate):
        predicate = predicate[:group.start()] + reduce_group(group) + predicate[group.end():]
    return predicate in ("test", "false")


def literal_path(token):
    if token.startswith("r"):
        return token.split('"', 1)[1].rsplit('"', 1)[0]
    escapes = {"n": "\n", "r": "\r", "t": "\t", "0": "\0"}

    def unescape(match):
        value = match[0][1:]
        if value.startswith("\n"):
            return ""
        if value.startswith("u{"):
            return chr(int(value[2:-1], 16))
        if value.startswith("x"):
            return chr(int(value[1:], 16))
        return escapes.get(value, value)

    return re.sub(r"\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|\n\s*|.)", unescape, token[1:-1])


# Skip macro token trees: a mod in a macro definition is not a declaration.
ITEM = re.compile(r"#\s*\[|\bmod\s+|\bmacro_rules\s*!\s*\w+\s*[({\[]|!\s*[({\[]")
PATH_ATTR = re.compile(r'\s*path\s*=\s*("")\s*$')
INCLUDE = re.compile(r'\binclude(?:_str|_bytes)?\s*!\s*[({\[]\s*("")')


def declarations(code, literals, directory, path_base, gated, start=0, end=None):
    end = len(code) if end is None else end
    while item := ITEM.search(code, start, end):
        start = item.end()
        local_gate = gated
        override = None
        if item[0].startswith("#"):
            bodies, start = attributes(code, item)
            for offset, body in bodies:
                local_gate |= requires_test(body)
                if attr := PATH_ATTR.fullmatch(body):
                    override = path_base / literal_path(literals[offset + attr.start(1)])
            module = MODULE.match(code, start)
        elif item[0].startswith("mod"):
            module = MODULE.match(code, item.start())
        else:
            start = closing(code, start - 1) + 1
            continue
        if not module:
            continue
        start = module.end()
        name, delimiter = module.groups()
        child_dir = directory / name
        if delimiter == "{":
            stop = closing(code, start - 1)
            inner = override or child_dir
            yield from declarations(code, literals, inner, inner, local_gate, start, stop)
            start = stop + 1
        elif override is not None:
            yield override, override.parent, local_gate
        else:
            yield directory / (name + ".rs"), child_dir, local_gate
            yield child_dir / "mod.rs", child_dir, local_gate


def check_test_modules(lib, sources, tests):
    pending = [(lib, lib.parent, False)]
    visited = set()
    reached = set()
    while pending:
        path, directory, gated = pending.pop()
        path = Path(os.path.relpath(path))
        directory = Path(os.path.relpath(directory))
        state = path, directory, gated
        if path not in sources or state in visited:
            continue
        visited.add(state)
        if path in tests:
            reached.add(path)
            if not gated:
                print("guard", path, "is reachable without a test gate")
        code, literals = sources[path]
        if "mod" in code:
            pending.extend(declarations(code, literals, directory, path.parent, gated))
    for path in sorted(tests - reached):
        print("guard", path, "has no mod declaration reachable from", lib)


def read_source(path):
    try:
        return path.read_text(encoding="utf-8")
    except UnicodeDecodeError as error:
        sys.exit(f"{path}: {error}")


def main():
    paths = os.fsdecode(sys.stdin.buffer.read()).split("\0")[:-1]
    separator = paths.index("--")
    tests = set(map(Path, paths[:separator]))
    production = list(map(Path, paths[separator + 1:]))
    exempt = set(map(Path, sys.argv[1:]))
    modules = {}
    owners = {}
    crate_root = re.compile(
        r"(?:(?:base|program|program/[^/]+|frontend/[^/]+|compile|backend/vm|driver/[^/]+|"
        r"runtime/native-unit)/)?src/lib\.rs"
    )
    for lib in sorted(production):
        if not crate_root.fullmatch(lib.as_posix()):
            continue
        root_code = mask_literals_and_comments(read_source(lib))
        modules[lib.parent] = set(re.findall(r"\bmod\s+(?:r#)?(\w+)\s*;", root_code))
        # The facade's re-exported modules share one namespace. It does not re-export fipe-native.
        if lib == Path("runtime/native-unit/src/lib.rs"):
            continue
        for name in sorted(modules[lib.parent]):
            if name in owners:
                print("duplicate", name, "declared in both", owners[name], "and", lib)
            else:
                owners[name] = lib
    crate_src = {}
    for path in [*production, *tests]:
        for parent in path.parents:
            if parent in modules:
                crate_src[path] = parent
                break
    tests.intersection_update(crate_src)
    seen = set()
    sources = {src: {} for src in modules}
    for path in [*production, *tests]:
        source = read_source(path)
        src = crate_src.get(path)
        if src is None and "test" not in source:
            continue
        literals = {}
        code = mask_literals_and_comments(source, literals if src else None)
        if src:
            sources[src][path] = code, literals
            if path in tests:
                continue
            for include in INCLUDE.finditer(code):
                target = path.parent / literal_path(literals[include.start(1)])
                target = Path(os.path.relpath(target))
                if target in tests:
                    print("guard", path, "includes test-named file", target)
        if path in exempt:
            continue
        line = inline_line(code)
        if line:
            print(line, path)
        if src and path != src / "lib.rs":
            for edge, offset in module_edges(path, src, code, modules[src]):
                if edge not in seen:
                    seen.add(edge)
                    line = 1 + code.count("\n", 0, offset)
                    print("edge", *edge, f"{path}:{line}")

    for src, files in sources.items():
        check_test_modules(src / "lib.rs", files, tests.intersection(files))


if __name__ == "__main__":
    main()
