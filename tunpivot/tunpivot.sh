#!/bin/sh
# Send every TCP connection made in this network namespace to a wirepivot gateway.
# Other containers join with network_mode: service:tunpivot. Outbound traffic is
# dropped by default, so nothing leaves directly while the tunnel is starting or down.
set -eu

log() { echo "tunpivot: $*" >&2; }
die() { log "$*"; exit 1; }
STATE=/run/tunpivot
TABLE=77

health() {
	# shellcheck source=/dev/null
	. "$STATE/proxy" 2>/dev/null || exit 1
	kill -0 "$(cat "$STATE/pid" 2>/dev/null)" 2>/dev/null || exit 1
	ip link show tun0 2>/dev/null | grep -q ',UP' || exit 1
	nc -w 3 "$ip" "$port" </dev/null >/dev/null 2>&1
}
[ "${1:-}" = health ] && { health; exit $?; }
[ $# -eq 0 ] || die "unknown argument: $1"

# One proxy URL, from the environment or a secret file.
if [ -n "${WIREPIVOT_PROXY_FILE:-}" ]; then
	url=$(tr -d '\r\n' <"$WIREPIVOT_PROXY_FILE") || die "cannot read WIREPIVOT_PROXY_FILE"
else
	url=${WIREPIVOT_PROXY:-}
fi
[ -n "$url" ] || die "set WIREPIVOT_PROXY, such as socks5://user:password@wirepivot:1080"
scheme=${url%%://*}
case $scheme in socks5 | http) ;; *) die "WIREPIVOT_PROXY must start with socks5:// or http://" ;; esac
rest=${url#*://}
rest=${rest%/}
hostport=${rest##*@}
userinfo=${rest%"$hostport"}
host=${hostport%:*}
port=${hostport##*:}
case $host in '' | *[\[\]/]*) die "WIREPIVOT_PROXY needs a host name or IPv4 address and a port" ;; esac
case $port in '' | *[!0-9]*) die "WIREPIVOT_PROXY needs a port, such as :1080" ;; esac
local_nets=${TUNPIVOT_LOCAL:-on}
case $local_nets in on | off) ;; *) die "TUNPIVOT_LOCAL must be on or off" ;; esac
sessions=${TUNPIVOT_MAX_SESSIONS:-1024}
case $sessions in '' | *[!0-9]*) die "TUNPIVOT_MAX_SESSIONS must be a number" ;; esac

[ -c /dev/net/tun ] || die "add the device /dev/net/tun"
if ! iptables -S OUTPUT >/dev/null 2>&1; then
	if iptables-legacy -S OUTPUT >/dev/null 2>&1; then
		ln -sf /usr/sbin/xtables-legacy-multi /usr/local/bin/iptables
		ln -sf /usr/sbin/xtables-legacy-multi /usr/local/bin/ip6tables
	else
		die "cannot change the firewall: add cap_add NET_ADMIN"
	fi
fi

# Fail closed before anything else. Loopback stays open for Docker's resolver.
iptables -P OUTPUT DROP
iptables -P FORWARD DROP
iptables -A OUTPUT -o lo -j ACCEPT
if ! { ip6tables -P OUTPUT DROP && ip6tables -P FORWARD DROP && ip6tables -A OUTPUT -o lo -j ACCEPT; } 2>/dev/null; then
	# Only a namespace without IPv6 may go on without an IPv6 firewall.
	[ "$(cat /proc/sys/net/ipv6/conf/all/disable_ipv6 2>/dev/null || echo 1)" = 1 ] ||
		die "cannot block IPv6: disable it for this container or allow ip6tables"
fi

# The proxy address is found outside the tunnel: an IPv4 literal, Docker's resolver,
# or the system resolver once at startup. Later lookups through the tunnel would
# return a virtual address.
docker_dns=false
grep -q '^nameserver 127\.0\.0\.11' /etc/resolv.conf && docker_dns=true
resolve() {
	case $host in *[!0-9.]*) ;; *)
		echo "$host"
		return
		;;
	esac
	if $docker_dns; then
		nslookup -type=a "$host" 127.0.0.11 2>/dev/null | awk '/^Name:/ { n = 1 } n && /^Address/ { print $2; exit }'
	elif [ -z "${ip:-}" ]; then
		getent ahostsv4 "$host" | awk 'NR == 1 { print $1 }'
	else
		echo "$ip"
	fi
}
ip=
until ip=$(resolve) && [ -n "$ip" ]; do
	log "waiting for $host to resolve"
	sleep 2
done

iptables -A OUTPUT -o tun0 -j ACCEPT
# Replies to inbound connections. Outbound flows match the proxy or local rules below.
iptables -A OUTPUT -m connmark --mark $TABLE -j ACCEPT
iptables -N PROXY
iptables -A OUTPUT -j PROXY
iptables -A PROXY -d "$ip" -p tcp --dport "$port" -j ACCEPT
if [ "$local_nets" = on ]; then
	for net in $(ip -4 route show scope link | awk '$1 ~ /\// && $3 != "tun0" { print $1 }'); do
		iptables -A OUTPUT -d "$net" -j ACCEPT
	done
fi

# Replies to inbound connections, such as a published web UI, leave the way they came.
gw=$(ip -4 route show default | awk '{ print $3; exit }')
gwdev=$(ip -4 route show default | awk '{ print $5; exit }')
iptables -t mangle -A PREROUTING ! -i tun0 -m conntrack --ctstate NEW -j CONNMARK --set-mark $TABLE
iptables -t mangle -A OUTPUT -j CONNMARK --restore-mark
if [ -n "$gw" ]; then
	ip rule add fwmark $TABLE lookup $TABLE priority $TABLE
	ip route add default via "$gw" dev "$gwdev" table $TABLE
fi

# The proxy keeps its route outside the tunnel when it is not on an attached network.
pin() {
	[ -z "${pinned:-}" ] || ip route del "$pinned/32" 2>/dev/null || true
	pinned=
	via=$(ip -4 route get "$1" | awk '{ for (i = 1; i < NF; i++) if ($i == "via") { print $(i + 1); exit } }')
	if [ -n "$via" ]; then
		ip route replace "$1/32" via "$via"
		pinned=$1
	fi
}
pin "$ip"

# A persistent device keeps the routes while tun2proxy restarts. Packets wait or drop.
ip tuntap add mode tun dev tun0
ip addr add 10.0.0.33/30 dev tun0
ip link set tun0 up
ip route add 0.0.0.0/1 dev tun0
ip route add 128.0.0.0/1 dev tun0

# Names with a dot get virtual addresses, so wirepivot receives the host name and
# resolves it at the exit. Single-label names, such as Compose services, go to Docker.
cp /etc/resolv.conf "$STATE/resolv.conf"
{
	echo 'no-resolv'
	echo 'cache-size=0'
	echo 'listen-address=127.0.0.1'
	echo 'bind-interfaces'
	echo 'user=root'
	echo 'server=10.0.0.34'
	if $docker_dns; then echo 'server=//127.0.0.11'; fi
} >"$STATE/dnsmasq.conf"
dnsmasq --conf-file="$STATE/dnsmasq.conf" --pid-file="$STATE/dnsmasq.pid"
echo 'nameserver 127.0.0.1' >/etc/resolv.conf

child=
stop() {
	[ -z "$child" ] || kill "$child" 2>/dev/null || true
	kill "$(cat "$STATE/dnsmasq.pid")" 2>/dev/null || true
	exit 0
}
trap stop INT TERM
log "sending traffic to $host:$port ($ip)"
while :; do
	printf 'ip=%s\nport=%s\n' "$ip" "$port" >"$STATE/proxy"
	tun2proxy-bin --tun tun0 --proxy "$scheme://$userinfo$ip:$port" --dns virtual \
		--max-sessions "$sessions" --verbosity "${TUNPIVOT_LOG:-warn}" --exit-on-fatal-error &
	child=$!
	echo "$child" >"$STATE/pid"
	while kill -0 "$child" 2>/dev/null; do
		sleep 5 &
		wait $! || true
		now=$(resolve) || now=
		if [ -n "$now" ] && [ "$now" != "$ip" ]; then
			log "$host moved from $ip to $now"
			iptables -R PROXY 1 -d "$now" -p tcp --dport "$port" -j ACCEPT
			# The firewall drops everything else while the tunnel routes are out of the way.
			ip route del 0.0.0.0/1 dev tun0 && ip route del 128.0.0.0/1 dev tun0
			pin "$now"
			ip route add 0.0.0.0/1 dev tun0 && ip route add 128.0.0.0/1 dev tun0
			ip=$now
			kill "$child" 2>/dev/null || true
		fi
	done
	wait "$child" || true
	log "tunnel stopped, starting again"
	sleep 1
done
