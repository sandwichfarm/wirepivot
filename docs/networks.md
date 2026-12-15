# Tor, I2P and other networks

An exit doesn't have to be a VPN. Any SOCKS5 proxy can be an external exit, including the SOCKS port of a Tor client, an I2P router or a SOCKS server on a mesh node. Use one in either of two ways:

- **As an exit.** It joins the default route's pool and takes general traffic like any other exit. Tor exit relays and I2P outproxies reach the public internet, so this works for clearnet destinations. See [Tor as an exit](#tor-as-an-exit) for the timing it needs.
- **For a network's own names.** Networks such as Tor, I2P and FIPS have names of their own: `.onion`, `.i2p` and `.fips`. A [rule](./routing.md#rules-and-pools) sends those names to a pool of proxies for that network, and the proxies take no other traffic.

```text
client ── wirepivot ─┬─ *.onion ── Tor pool ── tor:9050
                     ├─ *.i2p   ── I2P pool ── i2pd:4447
                     └─ default ── Main pool ── WireGuard exits
```

Set `allow_domains = true` in the gateway configuration. Clients must send names, not addresses: use `socks5h://` with curl, or turn on remote DNS in the client. A client that resolves names itself never reaches a name rule.

## Add a proxy for a network

In the console, open **Exits → Add exit**, choose **External SOCKS5** and pick a **Network**. The preset fills the usual local address and suggests a rule. Change anything before saving.

| Network | Address | Destinations | Health check |
| --- | --- | --- | --- |
| Tor | `127.0.0.1:9050` | `*.onion` | The gateway's HTTPS probes, which Tor reaches through an exit relay |
| I2P | `127.0.0.1:4447` | `*.i2p` | `reg.i2p:80`, a site inside I2P |
| FIPS | Your SOCKS server on a FIPS node, see [below](#fips) | `*.fips` | Add a `host:port` of a FIPS node you can reach |
| Other SOCKS5 | | | |

With **Use only for some destinations** on, saving does three things in one revision:

1. The proxy gets a pool of its own, named as you choose. If a pool of that name exists, the proxy joins it.
2. A rule at the top of the list sends the destinations to that pool. When the pool is down, those connections are refused. They are never sent to another exit.
3. If there were no pools yet, the other exits move to a pool named **Main**, which becomes the default route. Routing for everything else stays as it was.

A new pool waits up to 60 s to connect and 30 s for each health check, every 60 s. An onion service often takes 5–15 s to connect for the first time, and an I2P site can take 20 s or more. The gateway default of 4 s would cut both. Change these values under **Pools → Health checks**. The pool's **Connect budget** applies to every connection the pool's rule sends there.

The same setup in TOML:

```toml
allow_domains = true
default_route = { pool = "Main" }

[[exits]]
id = "vpn"
socks = "127.0.0.1:12001"
wg_config = "/etc/wirepivot/vpn.conf"

[[exits]]
id = "tor"
socks = "tor:9050"
isolate = "client"

[[exits]]
id = "i2p"
socks = "i2pd:4447"

[[pools]]
name = "Main"
exits = ["vpn"]

[[pools]]
name = "Tor"
policy = "failover"
exits = ["tor"]
rotation = { budget = 60, timeout = 30, interval = 60 }

[[pools]]
name = "I2P"
policy = "failover"
exits = ["i2p"]
probes = ["reg.i2p:80"]
rotation = { budget = 60, timeout = 30, interval = 60 }

[[rules]]
name = "Tor"
hosts = ["*.onion"]
to = { pool = "Tor" }

[[rules]]
name = "I2P"
hosts = ["*.i2p"]
to = { pool = "I2P" }
```

With pools, every exit belongs to one pool. Your other exits need a pool too, here **Main**, which the default route uses.

## Tor as an exit

A Tor client can carry general traffic. Each new circuit takes from under a second to more than 10 s to build, and stream isolation builds more of them. The gateway defaults of 2 s per health check and 4 s to connect are set for VPN exits, and with them a Tor exit keeps failing its checks. Put Tor exits in a pool with longer limits, such as a 60 s connect budget, 30 s check timeout and 60 s interval, and make that pool the default route or the target of a rule. With these limits, a test sent 12 fresh connections through a Tor exit with per-connection isolation. 11 succeeded, most within 2 s. The other failed at the Tor exit relay.

## Separate Tor circuits

Tor puts streams on separate circuits when they log in with different SOCKS credentials. Set **Stream isolation** on an external exit, or `isolate` in TOML, and wirepivot sends a made-up login for each:

| Value | A new circuit for each |
| --- | --- |
| `off` | Nothing. Tor picks circuits as usual |
| `client` | Client address. Clients don't share circuits, so one client's traffic can't be linked to another's at the exit |
| `host` | Destination name. Close to Tor Browser's per-site isolation |
| `connection` | Connection. The strongest separation, and the most circuits |

The login is a salted hash. It reveals neither the client address nor the destination, and it changes when the gateway restarts. Isolation needs a proxy without credentials of its own. Most other SOCKS5 servers ignore or refuse unexpected logins, so leave it off for them.

## Run the proxies

Run Tor and I2P next to the gateway and attach them to the gateway's network, as in the [container example](./docker.md).

```yaml
services:
  tor:
    image: osminogin/tor-simple
    networks: [proxies]
    restart: unless-stopped
  i2pd:
    image: purplei2p/i2pd
    command: --socksproxy.address=0.0.0.0 --httpproxy.enabled=false
    networks: [proxies]
    volumes: ["i2pd:/home/i2pd/data"]
    restart: unless-stopped
volumes:
  i2pd:
```

Bind the SOCKS ports only on that private network. An I2P router needs several minutes after its first start to find peers and fill its address book. Until then, names such as `reg.i2p` don't resolve and the pool stays down.

### FIPS

[FIPS](https://github.com/jmcorgan/fips) gives each node an `fd00::/8` address on a TUN device and resolves `<npub>.fips` names. It has no SOCKS server of its own. Run a small SOCKS5 server such as microsocks in the FIPS node's network namespace, so that it resolves `.fips` names and connects over the mesh. Then add that server as a FIPS exit. This setup has not been tested with wirepivot yet.

## What was checked

These ran end to end on a workstation through the gateway:

- Tor 0.4.9 as a clearnet exit with per-connection isolation, which gave a different exit relay for each connection. With the gateway's default limits it failed its checks. With the longer pool limits above, 11 of 12 connections succeeded.
- Onion services through a dedicated Tor pool. A first connection that took 13 s succeeded with the pool's 60 s budget. The gateway's default cut the same kind of connection at 2 s.
- `reg.i2p` through a dedicated i2pd 3.0 pool, over SOCKS5 and HTTP CONNECT.
- While a pool was still recovering, its names were refused and did not reach the clearnet exit.
- The Tor and i2pd services in the Compose example above, reached from another container on the same network.

FIPS has not been tested.
