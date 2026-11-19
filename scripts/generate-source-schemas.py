#!/usr/bin/env python3
"""Generate the private transfer Product mappings from their Rust definitions."""
import argparse
import difflib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "src/admission/transfer/schema.rs"

# File, public module, and products in packet schema order. Scalars use the
# copier for Copy types. Other specialized copiers live beside the registry.
GROUPS = {
    "ast": """Module Entry Name Expr ExprKind Argument ArgumentKind FieldValue Arm Pattern
        PatternKind PatternField Type TypeKind Constraint ConstraintKind Item ImportName
        ItemKind Member Field Limit ImplMember TypeParameter""",
    "typed": """Typed
        Bound Supply Cast Selected DeclaredExpression DeclaredConstructor Shape ConstructorShape
        FieldShape Root Access Dispatch DispatchRow Comparison Conversion MemberContractRead
        MemberContractUse MemberContract""",
    "ir": """Tables Instantiation InstantiationBindings Slot Meaning Constructor Field
        Definition Declaration Module Test Entry Projection Frequency Reason Node Kind Supply Arm
        Form Dispatch DispatchRow Implementation Receiver""",
    "mir": """Program ReceiverTarget ReceiverAdapter ReceiverComparison ReceiverContext
        ReceiverResult Body OpenBinding Local Block Statement Operand Rvalue Length Terminator
        Callee Witness""",
    "decl": "Declarations Namespace Declared Kind Spot",
    "limits/plan": "Place Check",
    "limits/holding": "Holding",
    "admission": """Member SourceExpression Place Named SourceContract ContractUse IndexedUse
        IndexedTarget Operation BodyOperation BodyRecord IndexedRow Use Row Requirements""",
    "types": "TypeName Obligation Scheme",
    "infer": "Local",
    "compile/admission": "CallShape BodyShape",
    "limits/known": "Integer End Range Failure Take Feed",
}
SCALARS = set("""ir::Frequency ir::Reason mir::ReceiverComparison mir::Operand mir::Length
    limits::known::Failure limits::known::Feed""".split())
RELEASE = {"mir::Program": "program", "admission::Requirements": "drop"}
REEXPORT = {file: file.split("/")[0] for file in
            ("documentation/header", "documentation/source", "limits/plan", "limits/holding")}

# The destination rebuilds these parser and checker outputs as empty fields.
OMIT = {
    "ast::Module": {"comments", "doc", "malformed", "errors"},
    "ast::Arm": {"documentation"},
    "ast::Item": {"doc"}, "ast::Field": {"doc"},
    "ast::ExprKind::Bind": {"doc"}, "ast::Member::Constructor": {"doc"},
    "ast::ImplMember::Named": {"doc"}, "ast::ImplMember::Constructor": {"doc"},
    "typed::Typed": {"documentation", "warnings", "tests"},
}

# Names imported at the definition site but referenced from the registry.
IMPORTS = {
    "Span": "crate::token::Span", "Magnitude": "crate::token::Magnitude",
    "Origin": "crate::resolve::Origin", "Type": "crate::types::Type",
    "Scheme": "crate::types::Scheme", "Obligation": "crate::types::Obligation",
    "Subst": "crate::types::Subst", "Known": "crate::limits::known::Known",
    "Check": "crate::limits::Check", "Local": "crate::infer::Local",
    "ExprId": "crate::ast::ExprId", "TypeId": "crate::ast::TypeId",
    "Module": "crate::ast::Module", "Rebuild": "crate::ir::Rebuild",
    "Mode": "crate::ir::Mode", "RefCell": "core::cell::RefCell",
    "Value": "crate::value::Value", "Text": "crate::documentation::Text",
    "Forest": "crate::value::resource::Forest",
}


def split_items(body):
    """Split Rust fields or variants, leaving nested generic and tuple types intact."""
    depth = 0
    start = 0
    for index, char in enumerate(body):
        if char in "<({[":
            depth += 1
        elif char in ">)}]":
            depth -= 1
        elif char == "," and depth == 0:
            yield body[start:index].strip()
            start = index + 1
    if body[start:].strip():
        yield body[start:].strip()


def definition(source, name):
    match = re.search(r"\b(struct|enum) " + name + r"\s*\{", source)
    if not match:
        raise ValueError(f"cannot find definition of {name}")
    start = match.end()
    depth = 1
    for end in range(start, len(source)):
        depth += (source[end] == "{") - (source[end] == "}")
        if depth == 0:
            return match[1], source[start:end]
    raise ValueError(f"unterminated definition of {name}")


def generate():
    output = ["// Explicit field mappings of the original checked products.\n"]
    for file, products in GROUPS.items():
        source = (ROOT / "src" / (file + ".rs")).read_text()
        source = re.sub(r"//[^\n]*|#\[[^\]]*\]", "", source)
        module = REEXPORT.get(file, file.replace("/", "::"))
        definitions = set(re.findall(r"\b(?:enum|struct|type) (\w+)", source))
        prefix = "Frozen" + "".join(part.title() for part in file.split("/"))
        def qualify(match):
            word = match[0]
            if word.startswith(("crate::", "alloc::", "core::")):
                return word
            if word.startswith(("ast::", "typed::", "ir::")):
                return "crate::" + word
            if word in definitions:
                return f"crate::{module}::{word}"
            return IMPORTS.get(word, word)
        def rust_type(value):
            return re.sub(r'\b\w+(?:::\w+)*', qualify, value.strip())
        def field(item):
            item = re.sub(r"^pub(?:\([^)]*\))?\s+", "", item)
            key, ty = item.split(":", 1)
            return key.strip() + ": " + rust_type(ty)
        def fields(path, body):
            retained, omitted = [], []
            for item in split_items(body):
                declaration = field(item)
                key = declaration.split(":", 1)[0]
                if key in OMIT.get(path, ()):
                    omitted.append(key)
                else:
                    retained.append(declaration)
            if set(omitted) != OMIT.get(path, set()):
                raise ValueError(f"unknown omitted field in {path}")
            return retained, omitted

        for name in products.split():
            path = module + "::" + name
            if path in SCALARS:
                output.append(f"scalars!(crate::{path});\n")
                continue
            kind, body = definition(source, name)
            header = f"product_{kind}!({prefix}{name}, crate::{path},"
            if kind == "struct":
                output.append(header + " {\n")
                kept, omitted = fields(path, body)
                output.extend("    " + item + ",\n" for item in kept)
                if omitted:
                    output.append("    ; " + ", ".join(omitted) + "\n")
                suffix = ", " + RELEASE[path] if path in RELEASE else ""
                output.append("}" + suffix + ");\n\n")
                continue
            named, tuples, units = [], [], []
            for item in split_items(body):
                variant, args = re.fullmatch(r"(\w+)\s*(.*)", item, re.S).groups()
                if args.startswith("{"):
                    kept, omitted = fields(path + "::" + variant, args[1:-1])
                    names = ", ".join(kept)
                    if omitted:
                        names += "; " + ", ".join(omitted)
                    named.append(f"{variant} {{ {names} }}")
                elif args.startswith("("):
                    names = ", ".join(f"v{i}: {rust_type(t)}" for i,t in enumerate(split_items(args[1:-1])))
                    tuples.append(f"{variant}({names})")
                elif not args:
                    units.append(variant)
                else:
                    raise ValueError(f"unsupported enum variant {item}")
            output.append(header + "\n")
            for variants in (named, tuples):
                output.append("    {\n")
                output.extend("        " + v + ",\n" for v in variants)
                output.append("    },\n")
            output.append("    { " + ", ".join(units) + " });\n\n")
    return "".join(output).rstrip() + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    options = parser.parse_args()
    generated = generate()
    if options.check:
        existing = SCHEMA.read_text()
        if generated != existing:
            print("".join(difflib.unified_diff(existing.splitlines(True), generated.splitlines(True),
                                               fromfile=str(SCHEMA), tofile="generated")), end="")
            raise SystemExit(1)
    else:
        SCHEMA.write_text(generated)
