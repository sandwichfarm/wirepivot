#!/usr/bin/env bash
# Drive the tunpivot lab and check that traffic goes through wirepivot and nothing leaks.
# Needs Docker, Internet access and a Linux wirepivot binary in WIREPIVOT_BIN.
set -euo pipefail
cd "$(dirname "$0")"
: "${WIREPIVOT_BIN:?set WIREPIVOT_BIN to a Linux wirepivot binary}"
WIREPIVOT_BIN=$(cd "$(dirname "$WIREPIVOT_BIN")" && pwd)/$(basename "$WIREPIVOT_BIN")
export WIREPIVOT_BIN
export TUNPIVOT_IMAGE=${TUNPIVOT_IMAGE:-tunpivot:test}
export COMPOSE_PROJECT_NAME=tunpivot-test
[[ -n "${SKIP_BUILD:-}" ]] || docker build -q -t "$TUNPIVOT_IMAGE" .. >/dev/null

password=$(head -c 18 /dev/urandom | base64 | tr -d '/+=')
mkdir -p config
printf 'lab:%s\n' "$password" >config/clients.auth
printf 'socks5://lab:%s@wirepivot:1080\n' "$password" >config/proxy.url
# A host address outside the remote sidecar's network, so its route goes through a gateway.
printf 'socks5://lab:%s@172.30.8.1:11080\n' "$password" >config/remote.url
chmod 600 config/clients.auth
cat >config/gateway.toml <<'EOF'
listen = "0.0.0.0:1080"
clients = ["172.30.0.0/16"]
client_auth = "/etc/wirepivot/clients.auth"
allow_domains = true
policy = "round_robin"
probe_urls = ["https://www.google.com/generate_204"]
[[exits]]
id = "plain"
socks = "172.30.8.11:1080"
EOF

failed=0
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*"; failed=1; }
check() { # name expected command...
  local name=$1 want=$2 got
  shift 2
  got=$("$@" 2>/dev/null) || true
  # shellcheck disable=SC2053 # the expectation is a glob
  if [[ "$got" == $want ]]; then pass "$name ($got)"; else fail "$name: wanted $want, got '${got}'"; fi
}
app() { docker compose exec -T app "$@"; }
code() { app curl -s -m "${2:-15}" -o /dev/null -w '%{http_code} %{remote_ip}' "$1"; }
cleanup() {
  [[ $failed == 0 ]] || docker compose logs --tail 40 tunpivot wirepivot || true
  docker compose down -v -t 1 >/dev/null 2>&1 || true
  rm -rf config
}
trap cleanup EXIT

docker compose up -d --quiet-pull --wait --wait-timeout 120 >/dev/null
for _ in $(seq 60); do
  grep -q 'plain: Ready' <<<"$(docker compose logs wirepivot 2>&1)" && break
  sleep 2
done

# Watch the sidecars' real interfaces (not tun0) for anything that is not lab-internal.
for service in app remote-app; do
  docker compose exec -T "$service" sh -c 'for i in $(ls /sys/class/net | grep ^eth); do tcpdump -lni "$i" -Q out "not net 172.30.0.0/16" 2>/dev/null >>/tmp/leaks & done; wait' &
done
sleep 2

check "HTTPS by name gets a virtual address" '200 198.18.*' code https://example.org
check "sibling service by name stays local" '200 172.30.9.*' code http://sibling 5
check "IPv4 literal goes through the tunnel" '301 1.1.1.1' code https://1.1.1.1
check "lan network has IPv6, so the next check means something" '*fd30:10::*' docker compose exec -T remote-app ip -6 addr show scope global
check "IPv6 literal is blocked" '000*' docker compose exec -T remote-app curl -s -m 5 -o /dev/null -w '%{http_code}' 'http://[2606:4700:4700::1111]/'
check "IPv6 by name is blocked" '000*' app curl -6 -s -m 5 -o /dev/null -w '%{http_code}' https://example.org
check "remote sidecar keeps the proxy route outside the tunnel" '*via 172.30.10.1*' docker compose exec -T remote ip -4 route get 172.30.8.1
check "remote sidecar reaches wirepivot through the host" '200 198.18.*' docker compose exec -T remote-app curl -s -m 15 -o /dev/null -w '%{http_code} %{remote_ip}' https://example.org
app sh -c 'echo probe | nc -u -w 1 9.9.9.9 123; echo probe | nc -u -w 1 9.9.9.9 443' || true
check "container is healthy" healthy docker inspect -f '{{.State.Health.Status}}' "$(docker compose ps -q tunpivot)"

docker compose exec -T tunpivot pkill -STOP -f tun2proxy-bin
check "IP literal is held while the tunnel hangs" '000*' code http://1.1.1.1 4
check "name is held while the tunnel hangs" '000*' code http://example.org 4
docker compose exec -T tunpivot pkill -CONT -f tun2proxy-bin
docker compose exec -T tunpivot pkill -f tun2proxy-bin
check "nothing answers in the moment after a crash" '000*' code http://1.1.1.1 1
sleep 4
check "tunnel recovers by itself" '200 198.18.*' code https://example.org

for service in app remote-app; do docker compose exec -T "$service" pkill tcpdump || true; done
sleep 1
leaks=$(app cat /tmp/leaks; docker compose exec -T remote-app cat /tmp/leaks)
if [[ -z "$leaks" ]]; then pass "no packet left outside the tunnel"; else fail "packets left outside the tunnel:"$'\n'"$leaks"; fi

# Replies to inbound connections from addresses outside the attached networks.
for address in $(docker run --rm --net=host nicolaka/netshoot:v0.13 sh -c "ip -4 -o addr show | awk '{print \$4}' | cut -d/ -f1 | grep -v -e '^127\.' -e '^172\.30\.'"); do
  check "published port answers $address" 200 docker run --rm --net=host nicolaka/netshoot:v0.13 curl -s -m 5 -o /dev/null -w '%{http_code}' "http://$address:18080/"
done

network=$(docker network ls -q -f "label=com.docker.compose.project=$COMPOSE_PROJECT_NAME" -f 'label=com.docker.compose.network=proxies')
container=$(docker compose ps -q wirepivot)
docker network disconnect "$network" "$container"
docker network connect --ip 172.30.9.20 --alias wirepivot "$network" "$container"
sleep 12
check "follows wirepivot to a new address" '200 198.18.*' code https://example.org


exit $failed
