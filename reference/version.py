#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""The version of OrcaSlicer that this is a port of, which version.sh has.

    reference/version.py            looks whether it is the same everywhere
    reference/version.py v2.6.0     sets it everywhere, but for the numbers of the comparison

The "Ported from OrcaSlicer" lines of the Rust files are not set, for they tell how far a move to another version is.
The website tells the version too, and is in its own repository: see docs/upgrading.md.
"""

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOME = ROOT / "reference/version.sh"
ORCASLICER = "https://github.com/OrcaSlicer/OrcaSlicer.git"

# The files that tell it, and how often each does.
TOLD = {
    "NOTICE": 1,
    "README.md": 3,
    "docs/development.md": 1,
    "docs/porting.md": 1,
    "crates/profiles/src/start.rs": 1,
}
MENTION = re.compile(r'((?:OrcaSlicer[ _]|self\.set\("version", "))(\d+\.\d+\.\d+)(?!:)')
PORTED = re.compile(r"Ported from OrcaSlicer (\d+\.\d+\.\d+):")


def home():
    return dict(re.findall(r"^(VERSION|COMMIT)=(\S+)$", HOME.read_text(), re.M))


def mentions(path):
    text = (ROOT / path).read_text()

    # A file's own "Ported from" line is counted with those of the others.
    return [version for _, version in MENTION.findall(PORTED.sub("", text))]


def check():
    """What is wrong, in words."""
    version, commit = home()["VERSION"], home()["COMMIT"]
    wrong = []

    for path, count in TOLD.items():
        found = mentions(path)

        if len(found) != count:
            wrong.append(f"{path} tells the version {len(found)} times, not {count}: put that right in version.py")

        wrong += [f"{path} says {other}" for other in found if other != version]

    if commit not in (ROOT / "NOTICE").read_text():
        wrong.append("NOTICE has another commit")

    return version, wrong


def put(version):
    tag = f"refs/tags/v{version}"
    found = subprocess.run(["git", "ls-remote", ORCASLICER, tag, tag + "^{}"], check=True, capture_output=True, text=True)
    lines = found.stdout.split("\n")[:-1]

    if not lines:
        sys.exit(f"OrcaSlicer has no version {version}")

    # Of a tag with a text of its own, the commit comes second.
    commit, before = lines[-1].split("\t")[0], home()

    for path in TOLD:
        file = ROOT / path
        text = file.read_text().replace(before["COMMIT"], commit)
        file.write_text("\n".join(line if PORTED.search(line) else MENTION.sub(rf"\g<1>{version}", line)
                                  for line in text.split("\n")))

    HOME.write_text(HOME.read_text().replace(before["VERSION"], version).replace(before["COMMIT"], commit))


def main():
    if len(sys.argv) > 1:
        version = sys.argv[1].removeprefix("v")

        if len(sys.argv) > 2 or not re.fullmatch(r"\d+\.\d+\.\d+", version):
            sys.exit(__doc__)

        put(version)

    version, wrong = check()
    ported = Counter(found for path in (ROOT / "crates").glob("**/*.rs") for found in PORTED.findall(path.read_text()))
    behind = {other: count for other, count in ported.items() if other != version}
    print(f"OrcaSlicer {version}. {ported[version]} files are ported from it"
          + "".join(f", {count} still from {other}" for other, count in sorted(behind.items())) + ".")

    if wrong:
        sys.exit("\n".join(wrong))


if __name__ == "__main__":
    main()
