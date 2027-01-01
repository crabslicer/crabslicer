#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Looks for a stable release of OrcaSlicer after the one that this is a port of, and writes the issue for moving to it.
# With --open it opens that issue, unless one for a move is open already or this release had its own. Needs gh, and
# Python. SINCE=2.5.4 is as if that were the version here.
set -euo pipefail
cd "$(dirname "$0")"

. ./version.sh
SINCE=${SINCE:-$VERSION}
REPOSITORY=${GITHUB_REPOSITORY:-crabslicer/crabslicer}

# GitHub's latest release is never a beta or a nightly build.
LATEST=$(gh api repos/OrcaSlicer/OrcaSlicer/releases/latest --jq .tag_name)
LATEST=${LATEST#v}
[[ "$LATEST" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "'$LATEST' is not a version as we know them" >&2; exit 1; }

if [ "$(printf '%s\n' "$SINCE" "$LATEST" | sort -V | tail -1)" = "$SINCE" ]; then
    echo "OrcaSlicer $LATEST is the latest, and CrabSlicer is a port of $SINCE"
    exit
fi

TITLE="Move to OrcaSlicer $LATEST"

if [ "${1:-}" = --open ]; then
    OPEN=$(gh issue list --repo "$REPOSITORY" --state open --limit 1000 --json title --jq '.[].title')
    ALL=$(gh issue list --repo "$REPOSITORY" --state all --limit 1000 --json title --jq '.[].title')

    if grep -q '^Move to OrcaSlicer ' <<< "$OPEN" || grep -qxF "$TITLE" <<< "$ALL"; then
        echo "OrcaSlicer $LATEST is out, and there is an issue already"
        exit
    fi
fi

mkdir -p build
./changes.py "v$LATEST" --since "v$SINCE" > build/changes.md
FITS=$(ORCA_SOURCE="build/versions/v$LATEST" ./fits.sh 2>/dev/null) || true

{
    echo "OrcaSlicer $LATEST is out. CrabSlicer is a port of $SINCE."
    echo
    echo "[docs/upgrading.md](https://github.com/$REPOSITORY/blob/main/docs/upgrading.md) has the steps, and which releases to wait with."
    echo
    echo "## What \`build.sh\` changes in OrcaSlicer"
    echo

    if [ -n "$FITS" ]; then
        echo "These no longer fit, and need a look first:"
        echo
        echo '```'
        head -c 5000 <<< "$FITS"
        echo '```'
    else
        echo "All of it still fits."
    fi

    echo

    # GitHub takes 65,536 characters. An @ would tell whoever has that name.
    if [ "$(wc -c < build/changes.md)" -gt 50000 ]; then
        head -c 50000 build/changes.md | sed '$d'
        echo
        echo "The rest did not fit here. \`./reference/changes.py v$LATEST\` writes it all."
    else
        cat build/changes.md
    fi
} | sed -e 's/@/@\&#8203;/g' > build/issue.md

if [ "${1:-}" = --open ]; then
    gh issue create --repo "$REPOSITORY" --title "$TITLE" --label enhancement --body-file build/issue.md
else
    echo "$TITLE: see reference/build/issue.md"
fi
