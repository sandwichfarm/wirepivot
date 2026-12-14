#!/usr/bin/env bash
# Decide which gateway jobs a change needs. Reads changed paths on stdin, one per line,
# and prints GitHub step outputs. Pass "all" to run everything (pushes to main, manual runs).
set -euo pipefail
admin=false rust=false
if [[ "${1:-}" == all ]]; then
  admin=true rust=true
else
  while IFS= read -r path; do
    case "$path" in
      .github/workflows/gateway.yml|scripts/changes.sh|tests/changes.sh|package.json|package-lock.json)
        admin=true rust=true ;;
      # The binary embeds the built console, and the live tunnel run drives it in a browser.
      admin/dist/*|tests/console.mjs) admin=true rust=true ;;
      admin/*|tests/admin-coverage.mjs|tests/fixture.mjs|tests/wg.test.mjs|tests/zip.mjs|tests/mullvad.test.mjs|tests/relays.mjs) admin=true ;;
      src/*|Cargo.toml|Cargo.lock|tests/unit.rs|tests/tunnels.py|scripts/coverage.sh|scripts/tools.sh|scripts/upstream.sh)
        rust=true ;;
    esac
  done
fi
printf 'admin=%s\nrust=%s\n' "$admin" "$rust"
