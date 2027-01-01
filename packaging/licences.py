#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Writes the licences of the libraries and fonts in the app.

    packaging/licences.py aarch64-apple-darwin x86_64-apple-darwin

With --json first, it writes them as the app reads them, for its window of licences.

Each library's own licence files are taken from where cargo keeps its source. Some are published without any: theirs are
in the folder beside this file, copied from their repositories. A library without a text stops the build. The same text
is written only once, below the names of all that have it.
"""

import json
import pathlib
import re
import subprocess
import sys

LICENCE = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|ofl|ufl)|[-_.](licen[cs]e|ofl|ufl)\b", re.I)
NOT_TEXT = {".rs", ".py", ".html", ".ttf", ".otf", ".toml", ".json", ".c", ".h", ".go", ".pl"}

HERE = pathlib.Path(__file__).parent
APACHE = HERE.parent / "LICENSES" / "Apache-2.0.txt"
BOOST = HERE.parent / "LICENSES" / "BSL-1.0.txt"

# The licences of libraries that are published without them, by the start of their repository's address.
KEPT = {
    "https://github.com/AccessKit/accesskit": [HERE / "licences" / "accesskit.txt", APACHE],
    "https://github.com/DoumanAsh/clipboard-win": [BOOST],
    "https://github.com/aclysma/profiling": [HERE / "licences" / "profiling.txt"],
    "https://github.com/emilk/egui": [HERE / "licences" / "egui.txt"],
    "https://github.com/gfx-rs/rspirv": [APACHE],
    "https://github.com/madsmtm/objc2": [HERE / "licences" / "objc2.txt"],
    # Has no licence file anywhere, but says MIT, and is by the author whom objc2's licence names.
    "http://github.com/SSheldon/rust-dispatch": [HERE / "licences" / "objc2.txt"],
}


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

    if not paths:
        paths = next((kept for start, kept in KEPT.items() if (package["repository"] or "").startswith(start)), [])

    for path in paths:
        yield path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip("\n").rstrip()


def describe(package):
    """What is told about a library, with its authors, as not every licence names them."""
    return {
        "name": package["name"],
        "version": package["version"],
        "licence": package["license"] or "see its licence",
        "authors": ", ".join(re.sub(r"\s*<[^>]*>", "", author) for author in package["authors"]),
    }


def title(library):
    """What a library is called above its licence."""
    name = f"{library['name']} {library['version']} ({library['licence']})"

    return f"{name}, by {library['authors']}" if library["authors"] else name


def main():
    targets = sys.argv[1:]
    is_json = targets[:1] == ["--json"]
    found = {}

    for target in targets[is_json:] or sys.exit(__doc__):
        found.update(libraries(target))

    # Each text, with the libraries that have it.
    owners = {}
    without = []

    for package in sorted(found.values(), key=lambda package: (package["name"], package["version"])):
        library = describe(package)
        own = list(dict.fromkeys(text for text in texts(package) if text))

        for text in own:
            owners.setdefault(text, []).append(library)

        if not own:
            without.append(f"{title(library)}  {package['repository'] or ''}".rstrip())

    if without:
        sys.exit("Without the text of their licence, which belongs in KEPT:\n" + "\n".join(without))

    sys.stdout.reconfigure(encoding="utf-8", newline="\n")

    if is_json:
        json.dump([{"libraries": owned, "text": text} for text, owned in owners.items()], sys.stdout, ensure_ascii=False)

        return

    parts = ["The app has these libraries and fonts in it, each under its own licence."]
    parts += ["\n".join(map(title, owned)) + "\n\n" + text for text, owned in owners.items()]

    print(f"\n\n{'=' * 80}\n\n".join(parts))


if __name__ == "__main__":
    main()
