#!/usr/bin/env bash
# Test independent changes against a throwaway Git tree. Never touch the working index.
set -euo pipefail
plan="$PWD/scripts/inputs.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
git init -q
base=$(git write-tree)
original=$("$plan" "$base")
for path in README.md tests/unit.rs tests/fixture.mjs docs/start.md site/index.html .github/workflows/gateway.yml compose.yaml Dockerfile scripts/image.sh scripts/upstream.sh admin/dist/app.js src/main.rs Cargo.lock Cargo.toml scripts/release.sh; do
  git read-tree "$base"
  blob=$(printf '%s' "$path" | git hash-object -w --stdin)
  git update-index --add --cacheinfo "100644,$blob,$path"
  result=$("$plan" "$(git write-tree)")
  case "$path" in
    Dockerfile|scripts/image.sh|scripts/upstream.sh)
      [[ "$result" != "$original" && "${result%%$'\n'*}" == "${original%%$'\n'*}" ]] ;;
    admin/dist/*|src/*|Cargo.*|scripts/release.sh)
      [[ "${result%%$'\n'*}" != "${original%%$'\n'*}" && "${result##*$'\n'}" != "${original##*$'\n'}" ]] ;;
    *) [[ "$result" == "$original" ]] ;;
  esac
done
echo "Release input checks passed"
