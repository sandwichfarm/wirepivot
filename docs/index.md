# wirepivot

Wirepivot gives your apps a single TCP proxy address backed by multiple WireGuard exits. Rust handles authentication, selection, capacity and forwarding. Each [wireproxy](https://github.com/windtf/wireproxy) worker runs a userspace WireGuard tunnel.

```text
                               ┌─ wireproxy A ── tunnel A
apps ── SOCKS5 / CONNECT ──────┤
            :1080              └─ wireproxy B ── tunnel B
```

Many apps can connect at once. Each TCP connection gets its own upstream connection. A browser can send many requests through one established stream, so multiple tabs can share an exit.

- [Run a gateway](./start.md) on Linux or macOS with two WireGuard configurations.
- [Choose a policy](./routing.md) and learn what happens to existing connections during failover.
- [Configure limits](./config.md), [use the console](./admin.md) or [run on Docker](./docker.md).

Wirepivot supports SOCKS5 CONNECT and HTTP/1.1 CONNECT. UDP, BIND and ordinary HTTP forwarding are outside its scope. To send all TCP traffic of a container without proxy settings, [route a whole app](./tunpivot.md) with the tunpivot sidecar. The source and release downloads currently require access to the private repository.
