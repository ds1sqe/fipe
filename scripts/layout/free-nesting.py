"""Compare Clippy's excessive_nesting hits in free functions with a list.

Reads `cargo clippy --message-format=json` on stdin. A hit counts toward the
outermost function that starts at column 0 and holds it: rustfmt indents
every item inside an `impl`, `trait` or inline `mod`, so those hits drop out.
Usage: free-nesting.py [LIST [ROOT]].
"""

import importlib.util
import json
import os
import re
import sys
from pathlib import Path

# Keep the source tree free of __pycache__.
sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("inline_modules", HERE / "inline-modules.py")
inline_modules = importlib.util.module_from_spec(spec)
spec.loader.exec_module(inline_modules)

FREE_FN = re.compile(
    r'^(?:pub\b\s*(?:\([^)]*\)\s*)?)?(?:(?:const|async|unsafe|extern\s*(?:"")?)\s+)*'
    r"fn\s+(?:r#)?(\w+)",
    re.MULTILINE,
)
SIGNATURE_TOKEN = re.compile(r"[{;(\[]")


def free_functions(source):
    """Yield (name, first line, last line) of each column-0 function with a body."""
    code = inline_modules.mask_literals_and_comments(source)
    for match in FREE_FN.finditer(code):
        # Skip parameter lists and array types such as `[u8; 4]` before the body.
        pos = match.end()
        while (token := SIGNATURE_TOKEN.search(code, pos)) and token[0] in "([":
            pos = inline_modules.closing(code, token.start()) + 1
        if token is None or token[0] == ";":
            continue
        end = inline_modules.closing(code, token.start())
        first = 1 + code.count("\n", 0, match.start())
        yield match[1], first, first + code.count("\n", match.start(), end)


def main():
    root = Path(sys.argv[2] if len(sys.argv) > 2 else HERE.parent.parent).resolve()
    listed = Path(sys.argv[1]) if len(sys.argv) > 1 else root / "scripts/layout/free-nesting.txt"
    hits = set()
    errors = 0
    for line in sys.stdin:
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") != "compiler-message":
            continue
        diagnostic = message["message"]
        if diagnostic["level"] in ("error", "error: internal compiler error"):
            errors += 1
            print(diagnostic["rendered"], end="", file=sys.stderr)
        code = diagnostic["code"]
        if code is None or code["code"] != "clippy::excessive_nesting":
            continue
        for span in diagnostic["spans"]:
            if span["is_primary"]:
                path = Path(os.path.relpath(root / span["file_name"], root))
                hits.add((path.as_posix(), span["line_start"]))
    if errors:
        print(f"free-nesting: FAIL: {errors} compiler errors", file=sys.stderr)
        print("See Documentation/development.md#clippy", file=sys.stderr)
        return 1

    found = set()
    functions = {}
    for path, line in sorted(hits):
        if path not in functions:
            functions[path] = list(free_functions((root / path).read_text(encoding="utf-8")))
        for name, first, last in functions[path]:
            if first <= line <= last:
                found.add(f"{path} {name}")
                break

    entries = listed.read_text(encoding="utf-8").splitlines()
    failures = []
    for before, after in zip(entries, entries[1:]):
        if before == after:
            failures.append(f"duplicate: {after}")
        elif before.encode() > after.encode():
            failures.append(f"order: {after} after {before}")
    failures += [f"unlisted: {entry}" for entry in sorted(found - set(entries))]
    failures += [f"stale: {entry}" for entry in sorted(set(entries) - found)]
    for failure in failures:
        print("free-nesting: FAIL:", failure)
        print("See Documentation/development.md#clippy")
    if failures:
        return 1
    print(f"free-nesting: OK ({len(entries)} listed)")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError) as error:
        if isinstance(error, KeyError):
            error = f"missing key {error}"
        print("free-nesting: FAIL:", error, file=sys.stderr)
        print("See Documentation/development.md#clippy", file=sys.stderr)
        sys.exit(1)
