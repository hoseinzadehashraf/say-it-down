#!/bin/bash
# Prints the version of the next release: the one in app/Cargo.toml or, if that is released already, the next
# number after the last release of the same series, such as 0.2.4 after 0.2.3
set -euo pipefail

version="$(sed -n 's/^version = "\([0-9.]*\)".*/\1/p' app/Cargo.toml | head -1)"
series="${version%.*}"
patch="${version##*.}"
last="$(git tag --list "v$series.*" | sed "s/^v$series\.//" | grep -xE '[0-9]+' | sort -n | tail -1 || true)"
if [ -n "$last" ] && [ "$last" -ge "$patch" ]; then
  patch=$((last + 1))
fi
echo "$series.$patch"
