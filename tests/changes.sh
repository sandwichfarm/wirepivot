#!/usr/bin/env bash
# Check that each kind of change selects the gateway jobs it can break.
set -euo pipefail
plan="$PWD/scripts/changes.sh"
expect() {
  local got
  got=$(printf '%s\n' "${@:2}" | "$plan" | tr '\n' ' ')
  [[ "$got" == "$1 " ]] || { echo "changes.sh ${*:2}: got '$got', want '$1'" >&2; exit 1; }
}
expect 'admin=false rust=true' src/pool.rs
expect 'admin=false rust=true' Cargo.lock tests/unit.rs
expect 'admin=false rust=true' tests/tunnels.py
expect 'admin=true rust=false' admin/Console.vue
expect 'admin=true rust=false' admin/ui.css tests/fixture.mjs
expect 'admin=true rust=false' admin/wg.js tests/wg.test.mjs tests/zip.mjs
expect 'admin=true rust=false' admin/mullvad.js tests/mullvad.test.mjs tests/relays.mjs
expect 'admin=true rust=true' admin/dist/app.js
expect 'admin=true rust=true' tests/console.mjs
expect 'admin=true rust=true' .github/workflows/gateway.yml
expect 'admin=true rust=true' package-lock.json
expect 'admin=false rust=false' Dockerfile scripts/image.sh
expect 'admin=false rust=false' README.md docs/routing.md
[[ $("$plan" all </dev/null | tr '\n' ' ') == 'admin=true rust=true ' ]]
echo "Job selection checks passed"
