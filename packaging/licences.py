#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes the licences of the libraries and fonts in the app.

    packaging/licences.py aarch64-apple-darwin x86_64-apple-darwin

Each library's own licence files are taken from where cargo keeps its source. A library without any is named with the
licence that it says it has. The same text is written only once, below the names of all that have it.
"""

import json
import pathlib
import re
import subprocess
import sys

LICENCE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|ofl|ufl)|[-_.](licen[cs]e|ofl|ufl)\b", re.I)
NOT_TEXT = {".rs", ".py", ".html", ".ttf", ".otf", ".toml", ".json", ".c", ".h", ".go", ".pl"}


def libraries(target):
    """The packages that are part of the app on a system, without those that only build or test it."""
    command = ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target]
    data = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
    packages = {package["id"]: package for package in data["packages"]}
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    waiting = [id for id, package in packages.items() if package["name"] == "crabslicer-app"]
    found = set()

    while waiting:
        id = waiting.pop()

        if id in found:
            continue

        found.add(id)

        for needed in nodes[id]["deps"]:
            if any(kind["kind"] is None for kind in needed["dep_kinds"]):
                waiting.append(needed["pkg"])

    # Our own have theirs beside this file.
    return {id: packages[id] for id in found if packages[id]["source"]}


def is_licence(path):
    """Whether it is a licence. Beside fonts, those are named after the font."""
    if path.suffix.lower() in NOT_TEXT or not path.is_file():
        return False

    return bool(LICENCE.search(path.name)) or (path.parent.name == "fonts" and path.suffix == ".txt")


def texts(package):
    """The licence files of a library, and of what it has inside, such as fonts."""
    folder = pathlib.Path(package["manifest_path"]).parent
    paths = [path for path in sorted(folder.rglob("*")) if is_licence(path)]

    # Of a library from a repository with several, they may be in the first folder.
    if not paths and package["source"].startswith("git+"):
        above = next((above for above in folder.parents if (above / ".git").exists()), folder)
        paths = [path for path in sorted(above.iterdir()) if is_licence(path)]

    for path in paths:
        yield path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()


def main():
    found = {}

    for target in sys.argv[1:] or sys.exit(__doc__):
        found.update(libraries(target))

    owners = {}
    without = []

    for package in sorted(found.values(), key=lambda package: (package["name"], package["version"])):
        name = f"{package['name']} {package['version']} ({package['license'] or 'see its licence'})"
        own = list(dict.fromkeys(text for text in texts(package) if text))

        for text in own:
            owners.setdefault(text, []).append(name)

        if not own:
            without.append(f"{name}  {package['repository'] or ''}".rstrip())

    parts = ["The app has these libraries and fonts in it, each under its own licence."]
    parts += ["\n".join(names) + "\n\n" + text for text, names in owners.items()]

    if without:
        parts.append("These come without the text of their licence. The folder LICENSES has the usual ones:\n\n" + "\n".join(without))

    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    print(f"\n\n{'=' * 80}\n\n".join(parts))


if __name__ == "__main__":
    main()
