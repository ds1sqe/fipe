"""Check or update the literal versions that Cargo and readers need."""

import json
from pathlib import Path
import re
import sys
import tomllib


def toml(path):
    try:
        return tomllib.loads(path.read_text())
    except tomllib.TOMLDecodeError as error:
        sys.exit(f"{path}: {error}")


def expect(path, field, actual, expected):
    if actual != expected:
        sys.exit(f"{path}: {field} is {actual!r}, expected {expected!r}")


# Match only dependency rows, including the inline examples in Markdown.
pin = re.compile(r'^`?fipe(?:-[\w-]+)? = (?:\{ version = )?"([^"]*)"', re.M)
install = re.compile(r"^cargo install fipe(?:-lsp fipe-dap)? --version (\S+) --locked$", re.M)
readme = Path("README.md")


def update(path, old, new):
    text = path.read_text()
    if path.suffix == ".json":
        result = text.replace(f'"version": "{old}"', f'"version": "{new}"')
    else:
        # Compare the whole quoted requirement, including any prerelease.
        result = pin.sub(lambda m: m[0].replace(f'"={old}"', f'"={new}"'), text)
        if path == readme:
            result = install.sub(lambda m: m[0].replace(f" {old} ", f" {new} "), result)
        if path == Path("Cargo.toml"):
            result = result.replace(f'\nversion = "{old}"', f'\nversion = "{new}"')
    if result != text:
        path.write_text(result)


def versions(write, fixtures):
    new = Path("VERSION").read_text().removesuffix("\n")
    number = r"(?:0|[1-9][0-9]*)"
    part = rf"(?:{number}|[0-9]*[a-zA-Z-][a-zA-Z0-9-]*)"
    if not re.fullmatch(rf"{number}\.{number}\.{number}(-{part}(\.{part})*)?", new):
        sys.exit("VERSION: expected one version line")

    root = Path("Cargo.toml")
    workspace = toml(root)["workspace"]
    old = workspace["package"].get("version")
    if not old:
        sys.exit("Cargo.toml: missing workspace.package.version")
    expected = old if write else new
    expect(root, "workspace.package.version", old, expected)
    members = {"fipe"}
    for directory in workspace["members"]:
        members.add(toml(Path(directory) / "Cargo.toml")["package"]["name"])

    manifests = {root: workspace["dependencies"]}
    provider = Path("adaptor/host/ffi/examples/linked-provider/rust-provider")
    for directory in [*fixtures, provider]:
        path = directory / "Cargo.toml.in"
        manifests[path] = toml(path)["dependencies"]
    for path, deps in manifests.items():
        for name, dep in deps.items():
            if name in members:
                value = dep if isinstance(dep, str) else dep.get("version")
                expect(path, name, value, "=" + expected)

    grammar = Path("language-support/tree-sitter")
    metadata = [grammar / "package.json", grammar / "tree-sitter.json"]
    for path in metadata:
        try:
            data = json.loads(path.read_text())
        except json.JSONDecodeError as error:
            sys.exit(f"{path}: {error}")
        expect(path, "version", data.get("metadata", data).get("version"), expected)

    docs = [
        readme,
        Path("Documentation/embedding.md"),
        Path("Documentation/data-views.md"),
        Path("Documentation/metadata-facts.md"),
        Path("Documentation/work-completion.md"),
        Path("adaptor/host/host-runtime/README.md"),
    ]
    for path in docs:
        text = path.read_text()
        expect(path, "dependency snippet", pin.findall(text), ["=" + expected])
        if path == readme:
            expect(path, "install commands", install.findall(text), [expected, expected])

    if write:
        for path in [*manifests, *docs, *metadata]:
            update(path, old, new)
        return

    for directory in [Path("."), Path("adaptor/host/ffi/tests/providers"), *fixtures]:
        path = directory / "Cargo.lock"
        for package in toml(path)["package"]:
            if package["name"] in members:
                expect(path, package["name"], package["version"], new)


if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in ("--check", "--write"):
        sys.exit("usage: version.py --check|--write FIXTURE...")
    versions(sys.argv[1] == "--write", list(map(Path, sys.argv[2:])))
