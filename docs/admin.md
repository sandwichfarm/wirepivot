# Admin console

The console is disabled by default. To enable it, prepare a service-owned state directory and an owner-only token file. Generate a separate high-entropy token, 32–256 printable ASCII characters without spaces. Keep it out of source control and shell arguments.

```sh
umask 077
openssl rand -hex 32 > /etc/wirepivot/admin.token
```

Add this section to the gateway TOML and restart.

```toml
[admin]
listen = "127.0.0.1:9090"
token_file = "/etc/wirepivot/admin.token"
state_file = "/var/lib/wirepivot/policy.json"
```

Open the exact configured IP and port in a browser. Use SSH local forwarding to the same loopback address and port for remote administration. The browser keeps the token in memory. Refreshing or signing out clears it.

## Monitor and drain

Overview shows active streams, readiness, throughput and recent checks. The chart samples every five seconds. The pool table shows up to an hour of probe results. Grey bars have no data. Select an exit to run an immediate check, drain new assignments or resume it. A drain does not break active streams. The last ready exit cannot be drained.

## Change policy

Edit rotation order, enabled exits, time ranges, thresholds and connection limits. Review the diff before applying. A successful update writes a new revision to disk and changes routing for new connections. Review rollback restores the previous settings as a new revision within the current session. A stale revision must be refreshed before saving.

A persisted policy takes precedence over startup policy and tuning. Before changing the exit inventory, stop the service and back up the state file outside its configured path. On the next start the TOML becomes the initial policy. Keep worker keys and bootstrap addresses on the host.

## Health and API

GET /readyz returns 200 when at least one enabled exit is healthy, otherwise 503. It is local and does not require a token. GET /api/status, POST /api/change and POST /api/policy require a bearer token. Mutations use JSON. Do not publish this port. Activity includes the most recent 128 state transitions and administration events, without request destinations.
