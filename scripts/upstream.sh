#!/usr/bin/env bash
# Fetch a pinned Linux worker into the given directory, verifying before extraction.
set -euo pipefail
case "$1" in
  amd64) sha=e88c1d090740373fc606c1bafd81d9a5eadc642cce5667616e20e9d7a444f51c ;;
  arm64) sha=370e00bd2167960d1ecd1c3c1439715bbaa94a0a110a2040468670c9af6021b6 ;;
  *) exit 2 ;;
esac
mkdir -p "$2"
archive=$(mktemp)
trap 'rm -f "$archive"' EXIT
curl -fsSL --retry 3 "https://github.com/windtf/wireproxy/releases/download/v1.1.3/wireproxy_linux_$1.tar.gz" -o "$archive"
printf '%s  %s\n' "$sha" "$archive" | sha256sum -c -
tar -xzf "$archive" -C "$2" wireproxy
chmod 755 "$2/wireproxy"
