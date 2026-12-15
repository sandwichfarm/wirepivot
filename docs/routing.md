# Rotation & recovery

## Policies

| Setting | What a new connection gets |
| --- | --- |
| round_robin | The next ready warm exit in configuration order, wrapping to the first. Open sessions spread evenly |
| random | A uniform draw from eligible warm exits, skipping the last choice whenever possible |
| failover | One active exit for everything. It switches only when the active exit goes down, or degrades when `degraded` is on, and never moves back on its own |

Each strategy works through a pool's exits in a [selection](#exit-selection) order: the configured order by default.

With `schedule = true`, random closes each session after its own random lifetime between `min` and `max`. The client reconnects and gets a fresh draw, so long-lived sessions change exit too. Lifetimes are independent, so clients do not all reconnect at once. Without a schedule, an open stream keeps its exit until it ends. The older `random_time` setting, which shared one exit for a window, loads as random with the schedule off.

Eligibility requires fresh health evidence, remaining capacity and an enabled warm exit that is not drained. A degraded exit is ready but failed a probe within the `failures` limit or answered slower than `slow` milliseconds. It keeps taking connections unless `degraded = true`, in which case healthy exits are preferred and degraded ones are a last resort. Distinct configs can share a public IP. Selection happens per gateway process.

## Exit selection

`select` decides which exits a strategy prefers. It is set for the gateway, or per pool, and never refuses a connection: when no exit fits the preference, any usable exit serves. Health, capacity, retries and a rule's country filter still apply first.

| select | Round robin | Random | Failover |
| --- | --- | --- | --- |
| order (default) | The next exit in order | A uniform draw | The first usable exit in order |
| spread | The least recently used exit apart from the last one | A draw among exits apart from the last one | On failure, the first exit apart from the failed one |
| speed, weighted | Turns in proportion to measured speed | A draw weighted by measured speed | On failure, the fastest usable exit |
| speed, fastest | The fastest usable exit | The fastest usable exit | On failure, the fastest usable exit |

Failover stays sticky under every selection. It only chooses again when the active exit fails.

**Location diversity** (`spread`) compares an exit with the last one used, at the chosen level. `city` means a different city is good enough, `country` a different country, and `continent` a different continent. Places come from each exit's `city` and `country`, and the continent from the country code. Exits in different countries also count as being in different cities, so a missing city does not hide a known country. When no exit is apart at the chosen level, a finer level is tried, then any usable exit. The console warns when exits lack a city or country, when a country code has no known continent, and when every exit is in one place. Round robin uses turns here rather than a fixed cursor, so the preference never starves an exit.

**Speed** tests each warm exit's download speed through its tunnel every `speed.every`, one exit at a time so tests do not share bandwidth. A test reads up to `speed.size` megabytes from `speed.url`, for at most 15 seconds after the headers. The result is averaged with the previous one. A failed test keeps the last result. Cold exits are not tested and keep their last result. Untested exits are weighted like the average of the tested ones and rank after them. With `floor` set, slower tested exits are used only when no other exit is usable. Tests use real bandwidth on each exit, so keep the interval long.

The warm pool follows the selection too. Location diversity starts the cold exit that is apart from the exits still serving, and speed starts the fastest measured cold exits first. With location diversity on, a warm exit that shares a place with another warm exit and has no open streams makes way for a cold exit apart from the rest. The cold exit starts first, and the idle one goes cold once the newcomer is ready, so the pool never shrinks and no stream is cut. A making-way exit takes new connections only when no other exit can. Exits swap one at a time, and failover's active exit and busy exits stay where they are. Turning diversity on, or changing its level, therefore reshapes an existing warm pool within a few health checks.

## Warm pool

`warm = N` keeps at most N enabled exits running, in priority order. The rest are cold: no worker process and no probes. When a warm exit goes down, or degrades with `degraded = true`, the next cold exit starts. The failed exit keeps its open sessions until the replacement passes its checks, then drains for up to `drain_seconds` and goes cold at the end of the queue, behind exits that never failed. If no cold exit is left, a failed exit stays warm and recovers in place. `warm = 0` keeps every exit warm.

## Health checks

Every warm worker starts together. Independent HTTPS requests traverse each worker’s SOCKS5 listener, including standbys. A successful response from any configured target counts for that round. Set more than one independent URL to avoid a single monitoring outage taking every exit out of service.

New or recovering exits require consecutive successful rounds. A ready exit leaves new assignments after `failures` consecutive failed rounds or hard upstream errors, after its worker exits, or when its health goes stale. Workers report their output to the gateway log with routine WireGuard lines filtered and a budget of 30 lines a minute each. Health and configuration events are logged too. The freshness bound is twice the configured interval. Failed checks and child restarts use jittered backoff capped at 60 seconds. A dead managed child is restarted. External processes require their own supervisor.

## During a switch

A planned policy change leaves open streams alone. A confirmed failure can be skipped on the next selection when capacity exists. Silent loss still takes time to detect. With the defaults a periodic check may start up to 5.5 seconds after the last round, with 2 seconds allowed for the response.

A transport failure or timeout before CONNECT succeeds allows one attempt on another eligible exit. A timeout can produce two remote TCP opens. Destination refusals are returned to the client. The gateway never replays application data. A broken established stream must reconnect. If every exit is down, the gateway refuses the connection and continues probing.

SIGTERM and SIGINT stop admission and allow streams to drain for up to 30 seconds by default. Allow additional time for child cleanup in the service manager. Use a process group or container to clean up children on a hard crash. A single host remains a failure domain.

## Rules and pools

A **pool** is a named group of exits with its own strategy, schedule, warm limit, health thresholds and, optionally, its own probe targets. Each exit belongs to one pool. Without pools, every exit is in one implicit group that uses the gateway's strategy and tuning, as before.

A **rule** sends matching connections to a pool, to one exit, to the default route, or blocks them. Rules are checked in order and the first enabled match wins. A connection that matches no rule takes the **default route**: every exit when there are no pools, otherwise one pool or Block.

A rule matches when every condition it sets matches:

| Condition | Matches |
| --- | --- |
| hosts | `example.com` (that name only), `*.example.com` (its subdomains, not the name itself), an IP address or a CIDR |
| ports | `443` or a range such as `9100-9199` |
| clients | The client's address, as an IP address or a CIDR. The console's Clients page lists the addresses it has seen. |

An empty condition matches anything. Name patterns only see names the client sends. A client that resolves names itself sends IP addresses, which only IP and CIDR patterns match. A rule that targets a pool can also narrow it to exits in some countries.

When a rule's pool or exit has no usable exit, the connection is refused. Set `fallback` on the rule to use the default route instead. To keep names such as `.onion` or `.i2p` off other exits, give them a rule with fallback off, or a Block rule. Blocked connections get SOCKS reply 2 (not allowed by ruleset) or HTTP 403.

Each pool keeps its own round-robin position and failover active exit. A country filter borrows exits without moving the pool's active one. A pool's warm limit counts its own members only. An exit that a rule targets directly stays warm while that rule is on, and a session pinned to one exit is never closed by a schedule. A connect retry stays within the rule's target.

Pool probe targets replace the gateway's `probe_urls` for that pool's exits. An `https://` URL must return 204, as the gateway probes do. A `host:port` target passes when the exit opens a connection to it. Use these for I2P or mesh exits that cannot reach clearnet probe URLs. A pool's connect budget replaces the gateway's `budget` for connections sent to it, for networks that connect slowly. See [Tor, I2P and other networks](./networks.md).
