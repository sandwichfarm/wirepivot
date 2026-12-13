#!/usr/bin/env bash
# Install only in the current runner's temporary directory.
set -euo pipefail
tools="$RUNNER_TEMP/wp-tools"
mkdir -p "$tools"
echo "$tools" >> "$GITHUB_PATH"
fetch() {
  local sum="$1" url="$2" member="$3"
  curl -fsSL --retry 3 "$url" -o "$tools/archive"
  printf '%s  %s\n' "$sum" "$tools/archive" | sha256sum -c -
  tar -xf "$tools/archive" -C "$tools" --strip-components="$4" "$member"
  rm "$tools/archive"
}
case "$1" in
  test)
    fetch 3fca950394a3c49457657c158b1619cec8dfd2647ae5b48746734c0ab969a522 \
      https://github.com/taiki-e/cargo-llvm-cov/releases/download/v0.9.1/cargo-llvm-cov-x86_64-unknown-linux-musl.tar.gz cargo-llvm-cov 0
    ;;
  build)
    fetch f9cc0d0a3d055ff276f097bf5fe0c879c674f27f1bd815fced4bdb0937264cb8 \
      https://github.com/rust-cross/cargo-zigbuild/releases/download/v0.25.0/cargo-zigbuild-x86_64-unknown-linux-musl.tar.xz cargo-zigbuild-x86_64-unknown-linux-musl/cargo-zigbuild 1
    fetch 02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239 \
      https://ziglang.org/download/0.15.2/zig-x86_64-linux-0.15.2.tar.xz zig-x86_64-linux-0.15.2 1
    ;;
  publish)
    fetch 3ff57ee1d323cf8ccb836f8fa4e59b9490aec0ebf596478e90f2ddd796bbb270 \
      https://github.com/cli/cli/releases/download/v2.107.0/gh_2.107.0_linux_amd64.tar.gz gh_2.107.0_linux_amd64/bin/gh 2
    fetch 0ab7a1d6932a213aed964ce97666c3077fe691c8606413674a8b3e0b9ec4cda0 \
      https://github.com/google/go-containerregistry/releases/download/v0.22.1/go-containerregistry_Linux_x86_64.tar.gz crane 0
    ;;
  *) exit 2 ;;
esac
