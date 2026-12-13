#!/usr/bin/env bash
# Compose two static binaries on distroless. No daemon, privileged container or persistent registry login.
set -euo pipefail
repo="ghcr.io/$GITHUB_REPOSITORY"
export DOCKER_CONFIG="$RUNNER_TEMP/wp-registry"
mkdir -p "$DOCKER_CONFIG"
printf '%s\n' '{"credHelpers":{"ghcr.io":"wirepivot"}}' > "$DOCKER_CONFIG/config.json"
cat > "$DOCKER_CONFIG/docker-credential-wirepivot" <<'HELPER'
#!/usr/bin/env python3
import json, os, sys
assert sys.argv[1] == 'get' and sys.stdin.read().strip() == 'ghcr.io'
json.dump(dict(Username=os.environ['GITHUB_ACTOR'], Secret=os.environ['GH_TOKEN']),sys.stdout)
HELPER
chmod 700 "$DOCKER_CONFIG/docker-credential-wirepivot"
export PATH="$DOCKER_CONFIG:$PATH"
(cd packages && sha256sum --check SHA256SUMS)
base=$(awk '/^FROM / {print $2}' Dockerfile)
for arch in amd64 arm64; do
  root="$RUNNER_TEMP/root-$arch"
  bin="$root/usr/local/bin"
  scripts/upstream.sh "$arch" "$bin"
  install -Dm644 examples/WIREPROXY-LICENSE "$root/usr/share/doc/wireproxy/LICENSE"
  tar -xzf "packages/wirepivot-linux-$arch.tar.gz" -C "$bin" wirepivot
  if [[ "$arch" == amd64 ]]; then
    "$bin/wirepivot" check examples/external.toml
    "$bin/wireproxy" -v
  fi
  tar --sort=name --owner=0 --group=0 --mtime=@0 -C "$root" -cf "$root.tar" usr
  crane mutate "$base" --platform "linux/$arch" --append "$root.tar" \
    --entrypoint /usr/local/bin/wirepivot --cmd serve,/etc/wirepivot/gateway.toml \
    --user 65532:65532 --exposed-ports 1080/tcp --label "org.opencontainers.image.source=https://github.com/$GITHUB_REPOSITORY" \
    --tag "$repo:$IMAGE-$arch"
done
crane index append -m "$repo:$IMAGE-amd64" -m "$repo:$IMAGE-arm64" -t "$repo:$IMAGE"
crane tag "$repo:$IMAGE" latest
crane digest "$repo:latest"
gh api --method POST "repos/$GITHUB_REPOSITORY/git/refs" -f ref="refs/tags/image-$IMAGE" -f sha="$GITHUB_SHA"
