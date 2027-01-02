#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Tells what changed in OrcaSlicer since the version that this is a port of, in the parts that are ported.

    reference/changes.py v2.6.0                         a report, as Markdown
    reference/changes.py v2.6.0 --diff slice_mesh_ex    the changes in the functions with that in their name

Which files and functions are ported comes from the "Ported from OrcaSlicer" lines in the Rust code. Comments, spaces
and #includes do not count as changes. Needs git, and Python 3.9 or newer. OrcaSlicer's versions are kept in
reference/build/versions.
"""

import argparse
import contextlib
import difflib
import io
import json
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
VERSIONS = HERE / "build" / "versions"
LIBRARY = "src/libslic3r/"
TESTS = ("tests/libslic3r", "tests/fff_print")
PROFILES = "resources/profiles"
# Stands for every function of a file.
WHOLE = "*"
# The first lines of the report, which are known last.
IN_SHORT = []
# From the bottom up, as they are to be ported.
CRATES = ["geometry", "voronoi", "clipper", "mesh", "slicing", "toolpaths", "supports", "gcode", "simulation", "profiles", "project"]
# What a setting is called and where it is shown changes no print.
ONLY_SHOWN = re.compile(r"->(label|full_label|category|tooltip|sidetext|mode|gui_type|gui_flags|height|width|multiline"
                        r"|full_width|is_code|readonly|enum_labels)\b")


def fetch(version):
    """The folder with that version of OrcaSlicer, which is fetched the first time."""
    folder = VERSIONS / version

    if not (folder / LIBRARY).is_dir() or not (folder / PROFILES).is_dir():
        print(f"fetching OrcaSlicer {version}", file=sys.stderr)
        VERSIONS.mkdir(parents=True, exist_ok=True)

        if not folder.exists():
            subprocess.run(["git", "-c", "advice.detachedHead=false", "clone", "-q", "--depth", "1", "--branch", version,
                            "--filter=blob:none", "--sparse", "https://github.com/OrcaSlicer/OrcaSlicer.git", folder],
                           check=True)

        subprocess.run(["git", "-C", folder, "sparse-checkout", "set", LIBRARY, "deps_src", PROFILES, *TESTS], check=True)

    return folder


def read(path):
    return path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n") if path.is_file() else None


# ---- C++

TOKEN = re.compile(r'//(?:[^\n\\]|\\.|\\\n)*|/\*.*?\*/|R"(\w*)\(.*?\)\1"|"(?:[^"\\\n]|\\.)*"'
                   r"|(?<![0-9a-zA-Z_])'(?:[^'\\\n]|\\.)+'", re.S)


def without_comments(text):
    return TOKEN.sub(lambda found: " " if found[0].startswith("/") else found[0], text)


def one_branch(text):
    """Leaves out directives, and of #if and #else all but the first branch, so that the braces match."""
    lines, skipped = [], []  # One item for each #if that we are in: whether this branch is left out.
    text = re.sub(r"\\\n", " ", text)

    for line in text.split("\n"):
        directive = re.match(r"\s*#\s*(\w+)\s*(.*)", line)

        if not directive:
            if not any(skipped):
                lines.append(line)

            continue

        word, rest = directive[1], directive[2].strip()

        if word in ("if", "ifdef", "ifndef"):
            skipped.append(word == "if" and rest == "0")
        elif word in ("else", "elif") and skipped:
            skipped[-1] = not skipped[-1]
        elif word == "endif" and skipped:
            skipped.pop()

    return "\n".join(lines)


def closing(text, start):
    """The place after the brace that closes the one at `start`."""
    depth = 0

    for found in re.compile(TOKEN.pattern + r"|[{}]", re.S).finditer(text, start):
        if found[0] == "{":
            depth += 1
        elif found[0] == "}":
            depth -= 1

            if depth == 0:
                return found.end()

    return len(text)


def name_of(header, scope):
    test = re.match(r'\s*(?:TEST_CASE|SCENARIO|TEST_CASE_METHOD|TEMPLATE_TEST_CASE)\s*\([^"]*"((?:[^"\\]|\\.)*)"', header)

    if test:
        return test[1]

    header = re.sub(r"\btemplate\s*<[^{};]*?>\s*(?=[\w:])", "", header)
    found = re.search(r"((?:[\w~]+(?:<[^<>()]*>)?\s*::\s*)*(?:operator\s*(?:\(\)|[^\s(]+|\s\w+)|~?\w+))\s*\(", header)

    if not found:
        return None

    return "::".join([*scope, re.sub(r"\s+", "", found[1])])


def functions(text):
    """The functions of a file by name, and the rest of it under None."""
    text = one_branch(without_comments(text))
    result, rest = defaultdict(list), []
    scopes, place, begin = [], 0, 0
    scan = re.compile(TOKEN.pattern + r"|[{};]", re.S)

    while found := scan.search(text, place):
        place = found.end()

        if found[0] == ";":
            rest.append(text[begin:place])
            begin = place
        elif found[0] == "}":
            rest.append(text[begin:found.start()])

            if scopes:
                scopes.pop()

            begin = place
        elif found[0] == "{":
            header = text[begin:found.start()]
            kind = re.search(r"\b(namespace|class|struct|union|extern)\b(?![^<]*>)([^(){}=]*)$", header)

            if kind and not (kind[1] == "struct" and ")" in header):
                words = re.findall(r"[\w:]+", re.split(r"(?<!:):(?!:)", kind[2])[0])
                words = [word for word in words if word != "final"]
                scopes.append(words[-1] if kind[1] in ("class", "struct", "union") and words else None)
                rest.append(header)
                begin = place
                continue

            place = closing(text, found.start())

            # The members that a constructor sets with braces come before its body.
            while after := re.compile(r"\s*(?:,[^{};]*)?\{").match(text, place):
                if "(" not in header:
                    break

                place = closing(text, after.end() - 1)

            name = name_of(header, [scope for scope in scopes if scope]) if "=" not in header.split("(")[0] \
                or "operator" in header else None

            (result[name] if name else rest).append(text[begin:place])
            begin = place

    rest.append(text[begin:])
    result = {name: "\n".join(bodies) for name, bodies in result.items()}
    result[None] = "\n".join(rest)

    return result


def packed(text):
    """Without spaces, but for those in strings and between words."""
    parts, place = [], 0
    squeeze = lambda code: re.sub(r"\s*(\W)\s*", r"\1", re.sub(r"\s+", " ", code))

    for found in TOKEN.finditer(text):
        parts += [squeeze(text[place:found.start()]), found[0]]
        place = found.end()

    return "".join([*parts, squeeze(text[place:])]).strip()


def same(one, other):
    return packed(one) == packed(other)


def size(old, new):
    """How many lines came and went."""
    lines = lambda text: [line for line in (re.sub(r"\s+", "", line) for line in text.split("\n")) if line]
    added = removed = 0

    for kind, a, b, c, d in difflib.SequenceMatcher(None, lines(old), lines(new), autojunk=False).get_opcodes():
        if kind != "equal":
            removed, added = removed + b - a, added + d - c

    return f"+{added} −{removed}"


# ---- What is ported


def ported():
    """For each crate its OrcaSlicer files, and the functions that are named with each. Then the version."""
    crates, versions = defaultdict(lambda: defaultdict(set)), Counter()

    for path in sorted((ROOT / "crates").glob("*/**/*.rs")):
        if "target" in path.parts:
            continue

        for found in re.finditer(r"^// [^\n]*[Pp]orted from OrcaSlicer (\d[\d.]*\d): (.*(?:\n// .*)*)", read(path), re.M):
            versions["v" + found[1]] += 1
            text = found[2].replace("\n//", "")
            files = list(re.finditer(r"(?<!Marlin's )\b[\w/]+\.(?:cpp|hpp|h)\b|\bArachne/\w+(?![\w/.])", text))

            for index, file in enumerate(files):
                end = files[index + 1].start() if index + 1 < len(files) else len(text)
                between = text[file.end():end]
                names = re.match(r"\s*\(([^()]*)\)", between)
                owner = re.match(r"'s (\w+)\(\)", between)
                listed = re.split(r"\band\b", names[1]) if names else owner.groups() if owner else []

                # "and what it calls" is not a name, but then the whole file matters, as when nothing is named.
                words = [word for part in listed for word in re.split(r"[,\s]+", part.strip())
                         if not re.match(r"\s*(what|its)\b", part) and re.fullmatch(r"[\w:]+", word)]

                if not words or "what" in between:
                    words.append(WHOLE)

                crates[path.relative_to(ROOT / "crates").parts[0]][file[0]].update(words)

    return crates, versions


def find(name, files, folder=None, names=()):
    """The file that a comment means: its whole path, or the end of it. If functions are named, one that has them."""
    if LIBRARY + name not in files and name not in files:
        inside = [path for path in files if path.startswith(LIBRARY + name + "/")]

        if inside:
            return inside

    paths = [path for path in files if path == name or path.endswith("/" + name)]
    names = [word.split("::")[-1] for word in names if word != WHOLE]

    if folder and names and len(paths) > 1:
        paths = [path for path in paths if any(word in read(folder / path) for word in names)] or paths

    return [min(paths, key=lambda path: (path != LIBRARY + name, not path.startswith(LIBRARY), len(path), path))] \
        if paths else []


def listing(folder, *where):
    return {path.relative_to(folder).as_posix() for part in where for path in (folder / part).rglob("*") if path.is_file()}


# ---- The report


def compare_file(old_text, new_text):
    """What became of each function: its name, the old and the new, where one of them may be None."""
    old, new = functions(old_text), functions(new_text)

    return [(name, old.get(name), new.get(name)) for name in [*old, *(name for name in new if name not in old)]
            if name not in old or name not in new or not same(old[name], new[name])]


def is_named(function, names):
    return function is not None and bool(names & set(function.split("::")))


def where_now(old, new, new_files):
    """The files that changed and have a function, for each name."""
    places = defaultdict(list)

    for path in sorted(new_files):
        if path.startswith(LIBRARY) and path.endswith((".cpp", ".hpp", ".h")):
            text = read(new / path)

            if text != read(old / path):
                for function in functions(text):
                    places[function].append(path.removeprefix(LIBRARY))

    return places


def report_code(old, new):
    crates, _ = ported()
    old_files, new_files = (listing(folder, LIBRARY, "deps_src") for folder in (old, new))
    counts, compared, missing = Counter(), {}, []
    elsewhere = None

    print("## Code\n")

    print("**Bold** functions are named in a `Ported from` line. Where a line names only the file, every function in it is "
          "listed. The numbers are lines that came and went.\n")

    for crate in sorted(crates, key=lambda name: (CRATES.index(name) if name in CRATES else 99, name)):
        shown = []
        wanted = defaultdict(set)

        for name, names in crates[crate].items():
            if name.startswith("tests/") or name.startswith("test_"):
                continue

            paths = find(name, old_files, old, names)

            if not paths:
                missing.append(f"{name} ({crate})")

            for path in paths:
                wanted[path] |= names

        for path in sorted(wanted):
            if path not in compared:
                after = read(new / path)
                compared[path] = None if after is None else compare_file(read(old / path), after)
                counts["files"] += 1
                counts["gone" if after is None else "changed" if compared[path] else "same"] += 1

            changes = compared[path]
            label = path.removeprefix(LIBRARY)

            if changes is None:
                moved = [other for other in new_files if other.rsplit("/", 1)[1].lower() == path.rsplit("/", 1)[1].lower()]
                shown.append(f"- `{label}`: **the file is gone**" + (f", see {', '.join(sorted(moved))}" if moved else ""))
                continue

            if not changes:
                continue

            named, others = [], defaultdict(list)

            for name, before, after in changes:
                text = f"`{name}`" if name else "outside of functions"
                kind = "New" if before is None else "Gone" if after is None else "Changed"

                if kind == "Changed":
                    text += f" {size(before, after)}"

                if kind == "Gone":
                    if elsewhere is None:
                        elsewhere = where_now(old, new, new_files)

                    places = [place for place in elsewhere.get(name, []) if place != label]
                    text += f" (see `{places[0]}`)" if places else ""

                if is_named(name, wanted[path]):
                    named.append(f"**{text}**" + ("" if kind == "Changed" else f" is {kind.lower()}"))
                else:
                    others[kind].append(text)

            counts["named"] += len(named)
            lines = [f"  - {line}" for line in named]

            if WHOLE in wanted[path]:
                lines += [f"  - {kind}: {', '.join(others[kind])}" for kind in ("Changed", "Gone", "New") if others[kind]]
            elif others:
                lines.append("  - Not named here: " + ", ".join(f"{len(others[kind])} {kind.lower()}" for kind in
                                                                ("Changed", "Gone", "New") if others[kind]))

            shown.append(f"- `{label}`:\n" + "\n".join(lines))

        print(f"### {crate}\n")
        print("\n".join(shown) if shown else "No changes.")
        print()

    IN_SHORT.append(f"**Code:** {counts['files']} files are ported from: {counts['same']} the same, "
                    f"{counts['changed']} changed, {counts['gone']} gone. Of the functions that are named, "
                    f"{counts['named']} changed.")

    if missing:
        print("**Named as ported from, but not found in the old version:** " + ", ".join(missing) + "\n")


def settings_of(text):
    """Every setting with its type and what is said about it, but for what is only shown."""
    text = one_branch(without_comments(text))
    adds = list(re.finditer(r'\badd(?:_nullable)?\(\s*"(\w+)"\s*,\s*(co\w+)', text))
    result = {}

    for index, found in enumerate(adds):
        end = adds[index + 1].start() if index + 1 < len(adds) else len(text)
        block = text[found.end():end]
        # Up to the end of the function that it is in.
        block = re.split(r"\n\}|\n *(?:for|if) *\(", block)[0]
        statements = re.findall(r'(?:"(?:[^"\\\n]|\\.)*"|[^;"])+;', block)
        kept = {packed(part) for part in statements if re.match(r"\s*def\s*->", part) and not ONLY_SHOWN.search(part)}
        kind, known = result.get(found[1], (found[2], set()))
        result[found[1]] = (found[2], known | kept)

    return result


def known_settings():
    lines = read(ROOT / "crates/profiles/src/settings.tsv").splitlines()
    return {line.split("\t")[0] for line in lines if line and not line.startswith("#")}


def profile_keys(folder):
    """The settings that profiles give, and how many do."""
    counts, bad = Counter(), []

    for path in sorted((folder / PROFILES).rglob("*.json")):
        try:
            content = json.loads(read(path).lstrip("\ufeff"), strict=False)
        except ValueError:
            bad.append(path.relative_to(folder / PROFILES).as_posix())
            continue

        if isinstance(content, dict) and content.get("type") in ("machine", "process", "filament"):
            counts.update(content.keys())

    return counts, bad


def report_settings(old, new):
    path = LIBRARY + "PrintConfig.cpp"
    before, after = settings_of(read(old / path)), settings_of(read(new / path))
    ours = known_settings()
    (old_used, _), (new_used, bad) = profile_keys(old), profile_keys(new)
    rules = set(re.findall(r'rule\("(\w+)"', read(ROOT / "crates/profiles/src/supported.rs")))

    def used(name):
        return f", in {new_used[name]} profiles" if new_used[name] else ""

    print("## Settings\n")
    fresh = sorted(after.keys() - before.keys(), key=lambda name: (-new_used[name], name))
    print(f"### New: {len(fresh)}\n\nThose that most profiles give come first.\n")
    print("\n".join(f"- `{name}` ({after[name][0]}){used(name)}" for name in fresh) or "None.")
    gone = sorted((before.keys() - after.keys()) & ours)
    print(f"\n### Gone: {len(gone)}\n")
    print("\n".join(f"- `{name}`" for name in gone) or "None.")
    print("\n### Changed\n\nAnother type, usual value, limit or choice.\n")
    lines, lists = [], []
    # A single value and a list with only that value look the same after this.
    bare = lambda said: {re.sub(r"ConfigOption\w+|FloatOrPercent|Nullable|[(){}]", "", part) for part in said} - {"def->nullable=true;"}

    for name in sorted(before.keys() & after.keys() & ours):
        (old_kind, old_said), (new_kind, new_said) = before[name], after[name]

        if old_kind != new_kind and bare(old_said) == bare(new_said):
            lists.append(f"`{name}`")
        elif (old_kind, old_said) != (new_kind, new_said):
            kind = f" {old_kind} → {new_kind}" if old_kind != new_kind else ""
            less, more = (sorted(one - other) for one, other in ((old_said, new_said), (new_said, old_said)))
            short = lambda parts: " ".join(f"`{part.removeprefix('def->').rstrip(';')[:110]}`" for part in parts) or "nothing"

            lines.append(f"- `{name}`{kind}{' (has a rule in supported.rs)' if name in rules else ''}"
                         + (f": {short(less)} → {short(more)}" if less or more else ""))

    print("\n".join(lines) or "None.")

    if lists:
        print(f"\nOf another type with the same value, mostly a list with one for each nozzle: {', '.join(lists)}.")

    IN_SHORT.append(f"**Settings:** {len(fresh)} new, of which profiles give {sum(new_used[name] > 0 for name in fresh)}, "
                    f"{len(gone)} gone, {len(lines)} changed, and {len(lists)} only of another type.")

    unknown = sorted((name for name in new_used if name not in ours and name not in after and name not in old_used),
                     key=lambda name: -new_used[name])

    print("\n### In profiles, but not a setting\n\nThese may have another name in the code, or none.\n")
    print("\n".join(f"- `{name}`{used(name)}" for name in unknown) or "None.")

    if bad:
        print(f"\nCould not be read: {', '.join(bad)}")

    print()


def report_tests(old, new):
    text = "\n".join(read(path) for path in (ROOT / "crates").glob("*/**/*.rs")) + read(ROOT / "docs/porting.md")
    names = set(re.findall(r"\btest_\w+\.cpp", text))
    old_files, new_files = (listing(folder, *TESTS) for folder in (old, new))
    counts = Counter()
    print("## Tests\n\nOf the files whose tests are ported:\n")
    paths = sorted(path for path in old_files if path.rsplit("/", 1)[1] in names)

    for path in paths:
        label, after = path.removeprefix("tests/"), read(new / path)

        if after is None:
            print(f"- `{label}`: **the file is gone**")
            continue

        changes = compare_file(read(old / path), after)

        if not changes:
            print(f"- `{label}`: the same")
            continue

        counts["changed"] += 1
        print(f"- `{label}`:")
        kinds = defaultdict(list)

        for name, before, now in changes:
            kind = "New" if before is None else "Gone" if now is None else "Changed"
            kinds[kind].append((f"“{name}”" if name else "outside of tests") + (f" {size(before, now)}" if kind == "Changed" else ""))

        for kind in ("Changed", "Gone", "New"):
            if kinds[kind]:
                print(f"  - {kind}: {'; '.join(kinds[kind])}")

    fresh = sorted(path.removeprefix("tests/") for path in new_files - old_files if path.endswith(".cpp"))
    print(f"\nNew files: {', '.join(f'`{path}`' for path in fresh) or 'none'}.\n")

    IN_SHORT.append(f"**Tests:** {counts['changed']} of {len(paths)} files whose tests are ported have changes, and "
                    f"{len(fresh)} files are new.")


def report_profiles(old, new):
    before, after = (listing(folder, PROFILES) for folder in (old, new))
    brands = defaultdict(Counter)

    for path in before | after:
        if path.endswith(".json"):
            parts = path.removeprefix(PROFILES + "/").split("/")

            kind = "new" if path not in before else "gone" if path not in after else \
                "changed" if (old / path).read_bytes() != (new / path).read_bytes() else None

            if kind:
                brands[parts[0].removesuffix(".json")][kind] += 1

    old_brands, new_brands = ({path.removeprefix(PROFILES + "/")[:-5] for path in files
                               if path.count("/") == 2 and path.endswith(".json")} for files in (before, after))

    total = sum(brands.values(), Counter())
    print("## Profiles\n")

    IN_SHORT.append(f"**Profiles:** {total['new']} new, {total['changed']} changed and {total['gone']} gone, of "
                    f"{len(brands)} brands.")

    print(f"- New brands: {', '.join(sorted(new_brands - old_brands)) or 'none'}")
    print(f"- Gone: {', '.join(sorted(old_brands - new_brands)) or 'none'}\n")


def show_diff(old, new, pattern):
    crates, _ = ported()
    old_files = listing(old, LIBRARY, "deps_src")
    paths = sorted({path for names in crates.values() for name in names for path in find(name, old_files)})
    shown = 0

    for path in paths:
        after = read(new / path)

        for name, one, other in compare_file(read(old / path), after or ""):
            if name and pattern in name:
                shown += 1
                lines = [[line.rstrip() for line in (text or "").split("\n") if line.strip()] for text in (one, other)]

                print("\n".join(difflib.unified_diff(*lines, f"{old.name}/{path}: {name}", f"{new.name}/{path}: {name}",
                                                     lineterm="", n=4)))

    if not shown:
        sys.exit(f"no changed function has '{pattern}' in its name")


def main():
    _, versions = ported()
    usual = versions.most_common(1)[0][0]
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("version", help="the new version, such as v2.6.0")
    options.add_argument("--since", default=usual, help=f"the old version, usually what is ported now ({usual})")
    options.add_argument("--diff", metavar="NAME", help="show the changes in the functions with this in their name")
    options = options.parse_args()

    for version in (options.version, options.since):
        if not re.fullmatch(r"v\d+\.\d+\.\d+[\w.-]*", version):
            sys.exit(f"'{version}' is not a version such as v2.6.0")

    old, new = fetch(options.since), fetch(options.version)

    if options.diff:
        show_diff(old, new, options.diff)

        return

    print(f"# OrcaSlicer {options.since} to {options.version}\n")

    if len(versions) > 1:
        print("The port is between versions: " +
              ", ".join(f"{count} files name {version}" for version, count in versions.most_common()) + ".\n")

    parts = io.StringIO()

    with contextlib.redirect_stdout(parts):
        for report in (report_code, report_settings, report_tests, report_profiles):
            report(old, new)

    print("\n".join(f"- {line}" for line in IN_SHORT) + "\n")
    print(parts.getvalue().rstrip())


if __name__ == "__main__":
    main()
