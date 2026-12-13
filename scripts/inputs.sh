#!/usr/bin/env bash
# Compute keys from tracked file content, independent of commit messages and timestamps.
set -euo pipefail
ref=${1:-HEAD}
binary=$(git ls-tree -r "$ref" -- Cargo.toml Cargo.lock src admin/dist admin/mark.svg scripts/release.sh | git hash-object --stdin)
image=$({ echo "$binary"; git ls-tree -r "$ref" -- Dockerfile .dockerignore scripts/upstream.sh scripts/image.sh examples/WIREPROXY-LICENSE; } | git hash-object --stdin)
printf 'binary=%s\nimage=%s\n' "$binary" "$image"
