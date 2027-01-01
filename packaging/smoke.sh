#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Starts a program with a window, and looks whether it is still there after a while: packaging/smoke.sh PROGRAM [FILE]
set -eu

"$@" &
APP=$!
sleep 15

if kill -0 $APP 2> /dev/null; then
    kill $APP
    echo "$1 stays open."
else
    wait $APP && CODE=0 || CODE=$?
    echo "$1 closed by itself, with code $CODE." >&2
    exit 1
fi
