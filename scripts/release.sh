#!/usr/bin/env bash
set -euo pipefail
mkdir -p packages
for entry in linux-amd64:x86_64-unknown-linux-musl linux-arm64:aarch64-unknown-linux-musl darwin-amd64:x86_64-apple-darwin darwin-arm64:aarch64-apple-darwin; do
  target=${entry#*:}
  platform=${entry%:*}
  rustup target add "$target"
  if [[ "$platform" == darwin-* ]]; then
    # Zig compiles the C dependencies. Use Rust's Mach-O linker for the
    # final binary. The Rust standard library requests c, m and iconv
    # even when dead stripping leaves only libSystem imports.
    stubs="$RUNNER_TEMP/wp-darwin"
    mkdir -p "$stubs"
    for lib in System c m iconv; do
      ln -sf "$RUNNER_TEMP/wp-tools/lib/libc/darwin/libSystem.tbd" "$stubs/lib$lib.tbd"
    done
    RUSTFLAGS="-C linker=rust-lld -C linker-flavor=ld64.lld -L native=$stubs" \
      cargo zigbuild --locked --release --target "$target"
  else
    cargo zigbuild --locked --release --target "$target"
  fi
  binary="target/$target/release/wirepivot"
  file "$binary"
  if [[ "$platform" == linux-amd64 ]]; then
    "$binary" check examples/external.toml
  fi
  tar -czf "packages/wirepivot-$platform.tar.gz" -C "target/$target/release" wirepivot
  cargo tree --locked --target "$target" > "packages/dependencies-$platform.txt"
done
(cd packages && sha256sum wirepivot-*.tar.gz > SHA256SUMS)
