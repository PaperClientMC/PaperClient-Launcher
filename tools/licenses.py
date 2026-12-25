#!/usr/bin/env python3
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT.parents[1] / "toolchains" / "build.sh"
TARGETS = {"x86_64-unknown-linux-gnu": "Linux", "x86_64-pc-windows-gnu": "Windows"}
PERMISSIVE = {
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0",
    "ISC", "MIT", "MIT-0", "Unicode-3.0", "Unicode-DFS-2016", "Unlicense", "Zlib",
}


def metadata(target):
    command = [str(BUILD)] if BUILD.exists() else ["cargo"]
    command += ["metadata", "--format-version", "1", "--locked", "--filter-platform", target]
    return json.loads(subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout)


# Makros laufen nur beim Bauen, sie und was nur sie brauchen zählt nicht mit
def shipped(data):
    packages = {package["id"]: package for package in data["packages"]}
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    todo = list(data["workspace_members"])
    seen = set()
    while todo:
        current = todo.pop()
        if current in seen or any("proc-macro" in target["kind"] for target in packages[current]["targets"]):
            continue
        seen.add(current)
        todo += [dep["pkg"] for dep in nodes[current]["deps"] if any(kind["kind"] is None for kind in dep["dep_kinds"])]
    return [packages[one] for one in seen - set(data["workspace_members"])]


def permissive(text):
    tokens = re.findall(r"[()]|[^()\s]+", re.sub(r"\s+WITH\s+", "_WITH_", text.replace("/", " OR ")))

    def either():
        good = both()
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            good = both() or good
        return good

    def both():
        good = single()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            good = single() and good
        return good

    def single():
        token = tokens.pop(0)
        if token != "(":
            return token.replace("_WITH_", " WITH ") in PERMISSIVE
        good = either()
        tokens.pop(0)
        return good

    return bool(tokens) and either()


def texts(package):
    folder = Path(package["manifest_path"]).parent
    names = re.compile(r"(un)?licen[cs]es?|copying|copyright|notice", re.I)
    found = [file for file in folder.rglob("*") if file.is_file() and names.match(file.relative_to(folder).parts[0]) and file.suffix not in (".rs", ".toml", ".html")]
    return ["\n".join(line.rstrip() for line in file.read_text("utf-8", "replace").strip().splitlines()) for file in sorted(found)]


def main():
    crates = {}
    used = {}
    bare = set()
    for target, system in TARGETS.items():
        for package in shipped(metadata(target)):
            name = f"{package['name']} {package['version']}"
            found = texts(package)
            for text in found:
                used.setdefault(text, set()).add(name)
            if not found:
                bare.add(f"{name} ({package['license']})")
            licence = package["license"] or f"see {package['license_file'] or 'crate'}"
            row = (package["name"], package["version"], licence, package["repository"] or f"https://crates.io/crates/{package['name']}")
            crates.setdefault(row, []).append(system)
    lines = [
        "# Rust crates",
        "",
        "Compiled into the launcher. Written by `tools/licenses.py`, do not edit.",
        "",
        "| Crate | Version | License | System | Source |",
        "| --- | --- | --- | --- | --- |",
    ]
    for row, systems in sorted(crates.items()):
        name, version, licence, source = row
        lines.append(f"| {name} | {version} | {licence} | {'both' if len(systems) == 2 else systems[0]} | {source} |")
    (ROOT / "licenses" / "CRATES.md").write_text("\n".join(lines) + "\n", "utf-8")
    rule = "=" * 100
    parts = ["License texts of the Rust crates in the launcher. Written by tools/licenses.py, do not edit."]
    parts += [f"{rule}\n{', '.join(sorted(names))}\n{rule}\n\n{text}" for text, names in sorted(used.items(), key=lambda one: sorted(one[1]))]
    parts.append(f"{rule}\nCrates that come without a license file, see CRATES.md for their source\n{rule}\n\n" + "\n".join(sorted(bare)))
    (ROOT / "licenses" / "CRATES.txt").write_text("\n\n".join(parts) + "\n", "utf-8")
    print(f"{len(crates)} crates, {len(used)} license texts, {len(bare)} crates without one")
    for name, version, licence, _ in sorted(crates):
        if not permissive(licence):
            print(f"check: {name} {version}: {licence}")


if __name__ == "__main__":
    sys.exit(main())
