#!/bin/sh
# Downloads the full Unicode 17.0 bidi conformance files for the ignored tests:
#   cargo test -p termy-engine --lib bidi -- --ignored
set -eu
dir="$(dirname "$0")/../tests/data/ucd"
mkdir -p "$dir"
for f in BidiTest.txt BidiCharacterTest.txt; do
    curl -sSfL "https://www.unicode.org/Public/17.0.0/ucd/$f" -o "$dir/$f"
done
