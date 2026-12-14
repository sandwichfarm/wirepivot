# Security & troubleshooting

## Egress controls

Use a dedicated account, protected configuration directories and verified upstream binaries. The gateway never dials client targets directly. Worker service discovery and peer endpoint resolution can use the host resolver. Use fixed IPs for these when necessary.

A SOCKS client can resolve hostnames before contacting the proxy. Use socks5h for remote resolution. Leave allow_domains off for untrusted clients. A hostname can resolve to a private or metadata address inside the tunnel. A gateway cannot enforce a post-resolution IP policy when the worker resolves the hostname. Filter destinations at the actual egress point, including private and metadata networks, and restrict outbound ports there.

The console's Mullvad relay browser is the one feature that makes the gateway connect out on its own. It calls `api.mullvad.net` over TLS from the gateway host, not through an exit, so Mullvad sees the host's address. Mullvad account numbers are relayed for one request and never stored or logged. Set `mullvad_api = ""` under `[admin]` to turn this off.

SOCKS username/password and HTTP Basic send credentials over the client-to-gateway connection without encryption. Use a private, authenticated encrypted transport across untrusted links. The same applies to remote upstream SOCKS credentials. Use end-to-end TLS for applications. Keep the listener off the public Internet.

## Diagnosing problems

| Symptom | Check |
| --- | --- |
| Listener refuses connections | Inspect client CIDRs, credentials, connection caps and file-descriptor limits |
| All exits stay down | Verify TLS trust, tunnel DNS, default routes and that a health target returns 204 without redirects |
| One worker restarts | Check unique keys, bind ports, executable path, file ownership and upstream config validation |
| Browser receives 403 | Use the configured numeric loopback address and exact port, including for SSH forwarding |
| Rotation looks stuck | Check connection reuse, the number of eligible exits and the active time window |
| Policy fails after an inventory edit | Check for duplicate IDs or addresses and keep an exit enabled in the [combined pool](./admin.md#manage-exits) |

Only local operators should inspect raw worker diagnostics. Avoid copying secrets or private destination data into support requests.
