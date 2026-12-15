# Configuration reference

Use TOML. Unknown fields fail validation. Bootstrap changes require restarting the gateway. The [admin console](./admin.md) can update routing without a restart.

## Listener

| Field | Meaning |
| --- | --- |
| listen | A literal address and nonzero port shared by both protocols |
| allow_anonymous | Explicit loopback-only opt-in, default false |
| client_auth | Path to an owner-only file containing one username:password pair. Required off loopback |
| clients | List of allowed client CIDRs. Required for non-loopback listeners |
| allow_private | List of explicit exceptions to reserved destination IP restrictions |
| allow_domains | Accept DNS names for resolution by the upstream. Default false |
| policy | [Selection mode](./routing.md): round_robin (default), random or failover. The older random_time loads as random with the schedule off |
| drain_seconds | Grace period for streams on shutdown and on a replaced or removed exit, default 30 |
| wireproxy | Absolute path to a trusted executable for managed exits |
| probe_urls | One to eight HTTPS URLs that return 204 |
| probe_ca | Optional PEM trust anchor for a private health endpoint |

## Exits

Define startup exits using **[[exits]]** tables or the `WIREPIVOT_EXITS` environment variable. The environment value is a JSON array with the same fields, appended after the TOML entries. Use paths to private files for secrets.

```sh
export WIREPIVOT_EXITS='[{"id":"local","socks":"127.0.0.1:12001","auth_file":"/etc/wirepivot/local.auth"}]'
```

With the [admin console](./admin.md#manage-exits) enabled, `[admin].web_exits` defaults to true. The optional `WIREPIVOT_WEB_EXITS` override accepts `true` or `false`. It never enables the console itself. At least one startup exit is required when the console or web editing is disabled.

The console's [Mullvad relay browser](./admin.md#add-mullvad-relays) calls `https://api.mullvad.net` from the gateway. Set `mullvad_api = ""` under `[admin]` to turn it off. Another `https://` origin may be set for testing. It is trusted through the system roots and `probe_ca`.

The combined pool supports up to 128 exits. Each needs a unique **id** of up to 48 ASCII letters, numbers, underscores or hyphens and a unique **socks** address with port. The optional **city** and **country** labels are shown in the console and drive [location diversity](./routing.md#exit-selection). Use two-letter ISO 3166 country codes. Worker addresses can use service names in external mode.

A managed worker requires **wg_config** and a loopback SOCKS address. Wirepivot generates independent credentials in an owner-only temporary wrapper for each worker. For external SOCKS5 workers, omit **auth_file** to connect without authentication. Set it to an owner-only file containing `username:password` when the proxy requires authentication. Wirepivot only offers the configured method. Passwords must contain 12–255 printable ASCII characters without spaces. Proxy and admin secrets are separate.

An external exit without `auth_file` may set **isolate** to `client`, `host` or `connection`. Wirepivot then sends each client, destination name or connection its own made-up SOCKS login, which Tor uses to keep them on separate circuits. The default is `off`. See [Tor, I2P and other networks](./networks.md).

## Tuning

Time values are seconds. **min** and **max** also accept durations such as `"45s"`, `"10m"`, `"1h30m"` or `"2h"`. Set these keys under **[tuning]**.

| Key | Default | Meaning |
| --- | --- | --- |
| schedule | false | Random only. Close each session after a random lifetime so the client reconnects onto a fresh exit |
| min / max | 10m / 45m | Session lifetime bounds for the schedule, up to 7 days |
| interval / timeout | 5 / 2 | Probe spacing up to 300 and a shorter positive deadline |
| passes | 2 | Consecutive checks for recovery, 1–20 |
| failures | 2 | Consecutive failed checks or upstream errors that remove a ready exit, 1–20. A stopped worker is removed at once |
| slow | 0 | Probe latency in milliseconds above which a ready exit is degraded, up to 60000. 0 is off |
| degraded | false | Treat degraded exits as failed: failover moves off them and the warm pool replaces them |
| warm | 0 | Most exits kept running at once, up to 128. 0 keeps every exit warm |
| total / limit | 4096 / 1024 | Gateway and per-exit connections, up to 1 million total |
| budget | 4 | Combined upstream setup budget, 1–120. Each attempt gets half |
| idle | 300 | Inactivity sampling interval, 1–86400. Streams can last up to two intervals without traffic |
| select | order | [Exit selection](./routing.md#exit-selection): `order`, `spread` (location diversity) or `speed` |
| spread | country | With `select = "spread"`, how far apart consecutive exits should be: `city`, `country` or `continent` |
| speed | | With `select = "speed"`, the download test table below |
| handover | false | **Experimental.** When a managed exit's profile changes to another WireGuard key or server, run the old and new tunnels side by side. The old tunnel keeps its streams and takes new ones until the new tunnel passes its checks, for at most 60 s. Then it drains for up to `drain_seconds`. A new tunnel whose SOCKS address is still held starts on a spare port of the same host. A change that keeps both the key and the server still waits for the old tunnel to stop |

Speed tests are set under **[tuning.speed]**, or **[pools.rotation.speed]** for a pool.

| Key | Default | Meaning |
| --- | --- | --- |
| url | `https://speed.cloudflare.com/__down?bytes=10000000` | An `https://` URL that returns 200 and a body of at least 64 KiB |
| every | 30m | Time between tests of one exit, 1m to 7 days. Accepts durations |
| size | 10 | Most megabytes read per test, 1–1000. A test also stops after 15 s |
| prefer | weighted | `weighted` shares new connections in proportion to speed. `fastest` sends them all to the fastest usable exit |
| floor | 0 | Mbps below which an exit is used only when no faster exit is usable. 0 is off |

```toml
[tuning]
select = "speed"
[tuning.speed]
every = "1h"
prefer = "fastest"
floor = 20
```

Selection settings are left out of the state file while they are at their defaults, so an older release can still load it.

Size limits for available memory and file descriptors. Each active stream needs two sockets at the gateway and two 16 KiB relay buffers, plus runtime and worker overhead. Additional sockets are used during probes and setup.

## Pools and rules

Optional. See [Rules and pools](./routing.md#rules-and-pools). With pools, every exit must be listed in exactly one pool, and `default_route` names a pool or is `"block"`.

```toml
default_route = { pool = "Clearnet" }

[[pools]]
name = "Clearnet"
policy = "round_robin"
exits = ["ams-01", "fra-02"]
[pools.rotation]
warm = 1

[[pools]]
name = "Tor"
policy = "random"
exits = ["tor-a", "tor-b"]
[pools.rotation]
schedule = true
min = "10m"
max = "45m"

[[rules]]
name = "Onion services"
hosts = ["*.onion"]
to = { pool = "Tor" }

[[rules]]
name = "No telemetry"
hosts = ["*.telemetry.example"]
to = "block"
```

| Key | Meaning |
| --- | --- |
| pools.name | 1–32 characters, unique. Up to 32 pools |
| pools.policy | round_robin (default), random or failover |
| pools.rotation | schedule, min, max, warm, interval, timeout, passes, failures, slow, select, spread and speed, with the same meaning and defaults as under [tuning]. Also budget, the connect budget for this pool's connections, 1–120. Unset or 0 uses the gateway's |
| pools.probes | Up to 8 `https://` URLs or `host:port` connect checks. Empty uses `probe_urls` |
| pools.exits | Member exit IDs in priority order |
| rules.name | 1–64 characters. Up to 64 rules |
| rules.hosts / ports / clients | Up to 64 host patterns, 16 ports or ranges and 16 client CIDRs |
| rules.countries | Lower-case country codes that narrow a pool target |
| rules.to | `{ pool = "…" }`, `{ exit = "…" }`, `"default"` or `"block"` |
| rules.fallback | Use the default route when the target has no usable exit. Off (refuse) by default |
| rules.off | Keep the rule but skip it |

Connection limits (`total`, `limit`, `idle`) and `degraded` stay gateway-wide. A pool may set its own `budget` for slow networks such as Tor and I2P.
