# Spike: switching exits without disconnecting clients

The question: when wirepivot changes exits, can a client's open connection carry on without a disconnect?

## Short answer

An open TCP connection cannot move to a different exit. No proxy can do this, at any level of the stack. Two other changes do work:

- **Make-before-break**: new connections switch to the new exit at once, while each open connection stays on the exit it started on until it ends. The client never sees a cut. The prototype on this branch does this for profile edits, with no failed requests.
- **QUIC over UDP**: QUIC connections are built to survive an address change, and one survived a mid-connection exit switch in a lab test. wirepivot only accepts SOCKS5 CONNECT, and deadhop only speaks TCP, so this would not help today.

## 1. Why a TCP connection can't change exit

The server identifies a TCP connection by four values: source address, source port, destination address and destination port. Through a WireGuard exit, the source address the server sees is the VPN provider's public address after NAT. A different exit means a different provider address. The server has no connection for the new address and replies with a reset.

TCP has no way to say "same connection, new address". Some low-level tricks look like they might help, but none do:

| Approach | Why it fails |
| --- | --- |
| `TCP_REPAIR` or CRIU socket migration | The upstream TCP state lives in wireproxy's userspace network stack (gVisor via `Tnet.DialContext`), not in the kernel. Even if moved, it would leave from the new exit's address, and the server would reset it. |
| Replaying the stream at the gateway | The gateway relays opaque CONNECT bytes, mostly TLS, so it can't tell where requests begin and end. Replaying is unsafe, because an operation could run twice. |
| Same tunnel, live peer change (wireguard-go `IpcSet`) | Sessions in the tunnel survive the reconfiguration. But their packets now leave through another server with another public address, so the server resets them. |
| Multipath TCP | Needs MPTCP support on the origin server and the client, and the gateway would have to be an MPTCP endpoint. VPN egress and most origin servers don't support it. |

So the client must reconnect for its session to change exit. The only open design choice is when to make it reconnect, and whether it notices.

## 2. What clients see today

`spike/harness.py` builds the two-peer WireGuard lab from `tests/tunnels.py` and runs two client workloads:

- **stream**: always mid-request, like a busy websocket or a download.
- **keepalive**: 0.5 s of think time between requests, like an HTTP/1.1 client. Before reusing a connection, it checks whether the connection was closed while idle, as urllib3 does.

A close noticed while idle is **absorbed**: the client opens a new connection and the application sees no error. A request whose reply never arrives is a **failure**.

Results on `main`, one run per cell. Times are seconds from workload start.

| Transition | drain_seconds | stream | keepalive | New sessions |
| --- | --- | --- | --- | --- |
| Random policy, scheduled lifetime (2 s) | any | Fails at 2 or 3 of 3 cuts (FIN or RST) | All 3 cuts absorbed | Rotate |
| Profile edit, same identity | 1 | Cut after the drain; mid-request when timing is unlucky | Absorbed | Go to the other exit |
| Profile edit, same identity | 600 | No failure | No failure | Go to the other exit; the edited exit stays `Warming` for the whole drain |
| Disable an exit in the policy | any | No failure (sessions are never cut) | No failure | Go to the other exit |
| One-exit pool, profile moved to another server | 1 | Cut | n/a | **Fail for 3.4 s** (1.1 to 4.5) |
| One-exit pool, profile moved to another server | 600 | No failure | n/a | **Fail for the whole drain** |

The last two rows are the problem. To replace an exit's tunnel, the gateway lets the old tunnel drain and stop first, and only then starts the new one, because they share a SOCKS port and possibly a WireGuard identity. A long drain protects open sessions, but nothing can serve new ones in the meantime.

## 3. Can two tunnels share a WireGuard identity?

`spike/same_key.py` opens a stream through wireproxy #1, then starts #2 against the same server peer and sends traffic through it:

| Identity of #2 | #2 works | #1's open stream afterwards |
| --- | --- | --- |
| Same private key, same peer | Yes | **Dies (timeout)** |
| Different private key, same peer | Yes | Survives |

WireGuard roams: the peer sends to the endpoint of the most recent handshake for a key. The newer tunnel therefore takes over the session, and the server's replies to the old tunnel's connections go to a process that doesn't know them.

So an exit whose private key and peer are unchanged can't overlap with its replacement, and the current wait is correct for it. An edit that changes the key or the server can overlap safely. Mullvad, Surfshark and Windscribe use one key for all servers, so for them, moving to another server counts as a different identity.

## 4. Prototype: make-before-break for tunnel replacement

The changes are in `src/inventory.rs`, `src/pool.rs` and `src/worker.rs`.

1. **Each backend records its WireGuard identity** (key and peer), using the same identity check as `validate_wg`.
2. **The replacement waits only for a real conflict.** It waits for a draining worker only when they share an identity or a SOCKS port, not for every managed worker.
3. **A port conflict gets a spare port.** If the old tunnel still holds the SOCKS port but has a different identity, the replacement runs beside it on a free loopback port. That port is internal, because the gateway connects to `backend.endpoint`.
4. **The old tunnel stands by.** When an exit's tunnel is replaced by one with a different identity, the worker keeps the old backend as a standby. New sessions use the standby until the replacement passes its health checks, then switch.
5. **The drain starts when the replacement is ready, not at the edit.** The standby is held until then, with a 60 s cap, so a short drain doesn't cut sessions before anything can take new ones.

Results for the one-exit pool, with the profile moved to another server:

| Build | drain_seconds | Open stream | New sessions |
| --- | --- | --- | --- |
| main | 1 | Cut at 2.2 s | Fail from 1.1 s to 4.5 s |
| main | 600 | Kept | Fail from 1.1 s to the end of the drain |
| prototype | 1 | Kept until 1 s after the replacement was ready, then cut | **No failure** (old exit until 3.2 s, then new) |
| prototype | 600 | **Kept** | **No failure** (old exit until 3.2 s, then new) |

With a long drain, switching an exit to another server is seamless. The open stream stays on the old server until it ends on its own, and new sessions get no gap. Edits that keep the same identity behave exactly as on `main`.

The prototype passes `cargo test`, clippy and `tests/tunnels.py`. It has no unit tests of its own, so the 100% Rust coverage gate would fail.

## 5. QUIC survives an exit change

`spike/quic_rebind.py` puts a UDP relay between an aioquic client and server. At 1.5 s, the relay moves the client's traffic from exit socket A to exit socket B.

- **Server's view:** it saw the connection's source change at 1.504 s, checked the new path, and continued.
- **Messages:** all 148 on one stream were echoed.
- **Delay:** the slowest round trip was 6.6 ms above the 20 ms pacing.

QUIC is built for this. A client's address can change mid-connection, as it does when a phone moves from Wi-Fi to mobile data, and RFC 9000 makes servers accept that change after checking the new path.

To use it, wirepivot would have to:

1. **Accept SOCKS5 UDP ASSOCIATE.** Today it accepts only CONNECT (`src/protocol.rs` rejects anything other than `05 01 00`).
2. **Relay datagrams to the exit's UDP association.** wireproxy's go-socks5 does relay UDP through the tunnel (`handleAssociate` dials with `Tnet`). However, it binds the UDP side to every host interface, so in Docker it would need to be locked down.
3. **Switch an association's exit by policy.**

Caveats:

- This was tested against aioquic on loopback, not through WireGuard.
- Real servers behind load balancers have to route by connection ID; most large ones do, which is unverified here.
- Clients must speak QUIC through SOCKS5 UDP, and few do. deadhop connects through SOCKS5 or HTTP CONNECT over TCP (`deadhop-relay/lnaddr/src/pool.rs`), so this path would not help it today.

## Recommendation

1. **Ship make-before-break for tunnel replacement, after hardening the prototype.**
   - **Fix:** clear stale standbys when an exit is removed, decide what the admin UI shows while a standby serves, and add tests up to the coverage gate.
   - **Benefit:** moving an exit to another server, or changing its key, stops interrupting anyone.
2. **Treat `drain_seconds` as the seamlessness setting, and document it.**
   - **Trade-off:** a large value means open sessions are never cut by an edit, at the cost of keeping old tunnels running.
   - **Default:** consider a much larger default than 30 s, since cuts are what deadhop logs as proxy disconnects.
3. **Keep the scheduled lifetime as an explicit opt-in to reconnects.**
   - **Why:** rotating a long-lived TCP session means ending it.
   - **Improvement:** wait for a quiet moment, then close cleanly with FIN instead of cutting mid-transfer. The harness already shows idle closes are absorbed by keep-alive clients. Websockets still see a close, though.
4. **Leave QUIC for later.** It only pays off once clients send UDP through the gateway.

## Not covered

- **Gateway restarts and redeploys still cut every session.** Making them seamless would need file-descriptor handoff between the old and new gateway processes, with wireproxy workers that outlive the gateway, and Coolify replaces the whole container. That is a separate, larger project.
- **Exit failures can't be seamless.** When the exit itself is gone, its connections are gone too.

## Reproduce

```sh
export WIREPROXY=~/go/bin/wireproxy OPENSSL=/opt/homebrew/opt/openssl@3/bin/openssl
cargo build
DRAIN=1   python3 spike/harness.py            # lifetime, profile-edit, disable, swap
DRAIN=600 python3 spike/harness.py swap
python3 spike/same_key.py
python3 -m venv .venv && .venv/bin/pip install aioquic
.venv/bin/python spike/quic_rebind.py
```

Set `WIREPIVOT=path/to/binary` to compare builds, and `OUT=file.json` to save results.
