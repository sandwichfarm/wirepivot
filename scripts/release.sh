#!/usr/bin/env bash
set -euo pipefail
mkdir -p packages
for entry in linux-amd64:x86_64-unknown-linux-musl linux-arm64:aarch64-unknown-linux-musl darwin-amd64:x86_64-apple-darwin darwin-arm64:aarch64-apple-darwin; do
  target=${entry#*:}
  platform=${entry%:*}
  rustup target add "$target"
  cargo zigbuild --locked --release --target "$target"
  binary="target/$target/release/wirepivot"
  file "$binary"
  if [[ "$platform" == linux-amd64 ]]; then
    "$binary" check examples/external.toml
  fi
  tar -czf "packages/wirepivot-$platform.tar.gz" -C "target/$target/release" wirepivot
  cargo tree --locked --target "$target" > "packages/dependencies-$platform.txt"
done
(cd packages && sha256sum wirepivot-*.tar.gz > SHA256SUMS)
