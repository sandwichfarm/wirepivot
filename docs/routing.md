# Rotation & recovery

## Policies

| Setting | What a new connection gets |
| --- | --- |
| round_robin | The next ready exit in configuration order, wrapping to the first |
| failover | The highest priority ready exit, with a hold period before returning to a recovered preferred exit |
| random | A uniform draw from eligible exits, skipping the last choice whenever possible |
| random_time | One shared exit for a random duration between min and max. A new draw occurs on the first connection after expiry or failure |

Eligibility requires fresh health evidence, remaining capacity and an enabled exit that is not draining. A busy timed exit can overflow to a spare without moving the timer. Distinct configs can share a public IP. Selection happens per gateway process.

## Health checks

Every worker starts together. Independent HTTPS requests traverse each worker’s SOCKS5 listener, including standbys. A successful response from any configured target counts for that round. Set more than one independent URL to avoid a single monitoring outage taking every exit out of service.

New or recovering exits require consecutive successful rounds. A ready exit leaves new assignments after `failures` consecutive failed rounds or hard upstream errors, after its worker exits, or when its health goes stale. Workers report their output to the gateway log with routine WireGuard lines filtered and a budget of 30 lines a minute each. Health and configuration events are logged too. The freshness bound is twice the configured interval. Failed checks and child restarts use jittered backoff capped at 60 seconds. A dead managed child is restarted. External processes require their own supervisor.

## During a switch

A planned policy change leaves open streams alone. A confirmed failure can be skipped on the next selection when capacity exists. Silent loss still takes time to detect. With the defaults a periodic check may start up to 5.5 seconds after the last round, with 2 seconds allowed for the response.

A transport failure or timeout before CONNECT succeeds allows one attempt on another eligible exit. A timeout can produce two remote TCP opens. Destination refusals are returned to the client. The gateway never replays application data. A broken established stream must reconnect. If every exit is down, the gateway refuses the connection and continues probing.

SIGTERM and SIGINT stop admission and allow streams to drain for up to 30 seconds by default. Allow additional time for child cleanup in the service manager. Use a process group or container to clean up children on a hard crash. A single host remains a failure domain.
