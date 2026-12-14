# Rotation & recovery

## Policies

| Setting | What a new connection gets |
| --- | --- |
| round_robin | The next ready warm exit in configuration order, wrapping to the first. Open sessions spread evenly |
| random | A uniform draw from eligible warm exits, skipping the last choice whenever possible |
| failover | One active exit for everything. It switches only when the active exit goes down, or degrades when `degraded` is on, and never moves back on its own |

With `schedule = true`, random closes each session after its own random lifetime between `min` and `max`. The client reconnects and gets a fresh draw, so long-lived sessions change exit too. Lifetimes are independent, so clients do not all reconnect at once. Without a schedule, an open stream keeps its exit until it ends. The older `random_time` setting, which shared one exit for a window, loads as random with the schedule off.

Eligibility requires fresh health evidence, remaining capacity and an enabled warm exit that is not draining. A degraded exit is ready but failed a probe within the `failures` limit or answered slower than `slow` milliseconds. It keeps taking connections unless `degraded = true`, in which case healthy exits are preferred and degraded ones are a last resort. Distinct configs can share a public IP. Selection happens per gateway process.

## Warm pool

`warm = N` keeps at most N enabled exits running, in priority order. The rest are cold: no worker process and no probes. When a warm exit goes down, or degrades with `degraded = true`, the next cold exit starts. The failed exit keeps its open sessions until the replacement passes its checks, then drains for up to `drain_seconds` and goes cold at the end of the queue, behind exits that never failed. If no cold exit is left, a failed exit stays warm and recovers in place. `warm = 0` keeps every exit warm.

## Health checks

Every warm worker starts together. Independent HTTPS requests traverse each worker’s SOCKS5 listener, including standbys. A successful response from any configured target counts for that round. Set more than one independent URL to avoid a single monitoring outage taking every exit out of service.

New or recovering exits require consecutive successful rounds. A ready exit leaves new assignments after `failures` consecutive failed rounds or hard upstream errors, after its worker exits, or when its health goes stale. Workers report their output to the gateway log with routine WireGuard lines filtered and a budget of 30 lines a minute each. Health and configuration events are logged too. The freshness bound is twice the configured interval. Failed checks and child restarts use jittered backoff capped at 60 seconds. A dead managed child is restarted. External processes require their own supervisor.

## During a switch

A planned policy change leaves open streams alone. A confirmed failure can be skipped on the next selection when capacity exists. Silent loss still takes time to detect. With the defaults a periodic check may start up to 5.5 seconds after the last round, with 2 seconds allowed for the response.

A transport failure or timeout before CONNECT succeeds allows one attempt on another eligible exit. A timeout can produce two remote TCP opens. Destination refusals are returned to the client. The gateway never replays application data. A broken established stream must reconnect. If every exit is down, the gateway refuses the connection and continues probing.

SIGTERM and SIGINT stop admission and allow streams to drain for up to 30 seconds by default. Allow additional time for child cleanup in the service manager. Use a process group or container to clean up children on a hard crash. A single host remains a failure domain.
