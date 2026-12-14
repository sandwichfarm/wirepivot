# Route a whole app

Some programs have no proxy setting, or ignore it for part of their traffic. **tunpivot** is a sidecar container that sends every TCP connection of the containers attached to it through wirepivot. The app needs no proxy support and no changes.

```text
app ─┐ shared network namespace
     └─ tunpivot ── SOCKS5 ── wirepivot ── exits
```

- Each connection goes to wirepivot as SOCKS5 CONNECT. Host names stay names: tunpivot answers DNS with a placeholder address and sends the original name, so wirepivot resolves it at the exit.
- Outbound traffic is dropped by default. Nothing leaves directly while the tunnel starts, restarts or waits for wirepivot.
- UDP and IPv6 are blocked. Apps that try QUIC or HTTP/3 fall back to TCP.
- Docker service names without a dot, such as `db`, resolve and connect directly on the attached networks.

tunpivot is built on [tun2proxy](https://github.com/tun2proxy/tun2proxy). It needs the `NET_ADMIN` capability and the `/dev/net/tun` device. Both stay inside the sidecar. The app itself needs no privileges.

## Same host as the gateway

The [container example](./docker.md) puts wirepivot on the `proxies` network. Attach tunpivot to the same network and use the service name and internal port.

1. Write the proxy URL to wirepivot-proxy.url with mode 0600. Use the credentials from `client_auth`. Percent-encode any `@`, `:` or `/` in the password.

   ```text
   socks5://user:password@wireproxy:1080
   ```

2. Add tunpivot to the app's Compose file. Replace the example app. Set `network_mode: service:tunpivot` on each app that should use the tunnel.

<<< ../tunpivot/compose.yaml

3. Run `docker compose up -d`. The app starts after tunpivot reports healthy. In the [admin console](./admin.md), the sidecar appears as one client.

The gateway's `clients` list must include the sidecar's address on the `proxies` network. If tunpivot shares more than one network with wirepivot, the service name may resolve to the other one. Attach the sidecar to one shared network only.

## Another host

Point tunpivot at the gateway's LAN address. Follow [connect from another device](./docker.md#connect-from-another-device) to publish the proxy port and set `client_auth`.

1. Use the published address in wirepivot-proxy.url, such as `socks5://user:password@192.0.2.10:3128`.
2. Remove the `proxies` network from the example. tunpivot then uses the default Compose network.
3. Add the remote host's LAN address to the gateway's `clients` list. Docker on that host sends the sidecar's connections from that address, so every sidecar on that host counts as one client.

tunpivot keeps a route to the gateway outside the tunnel through the host's Docker gateway, so the proxy address may be on any network the host can reach.

## Publish an app's ports

The app shares tunpivot's network, so publish its ports on the tunpivot service. Replies to these connections leave the way they came in and skip the tunnel.

```yaml
  tunpivot:
    ports: ["192.0.2.20:8080:8080"]
```

Docker cannot publish ports from an internal network such as `proxies`. To publish, also attach tunpivot to an ordinary network.

## Use your own images

Nothing needs to be built into the app image. Any image works behind the sidecar, including one you build yourself. Give it `network_mode: service:tunpivot` in Compose, or `--network container:tunpivot` with docker run. The image keeps its own user and needs no capabilities.

Do not set the app's own proxy settings to wirepivot as well. The sidecar already forwards every connection.

## Run a single command

Run any image in an existing sidecar's network to send a one-off command through wirepivot.

```sh
docker run --rm --network container:tunpivot curlimages/curl https://am.i.mullvad.net/json
```

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `WIREPIVOT_PROXY` | none | Proxy URL: `socks5://` or `http://`, credentials, IPv4 address or host name, port. |
| `WIREPIVOT_PROXY_FILE` | none | Read the proxy URL from this file instead, such as a Compose secret. |
| `TUNPIVOT_LOCAL` | `on` | Allow direct connections to the attached Docker networks. Set `off` to allow only the proxy. |
| `TUNPIVOT_MAX_SESSIONS` | `1024` | Connections handled at once. |
| `TUNPIVOT_LOG` | `warn` | tun2proxy log level: `off`, `error`, `warn`, `info`, `debug` or `trace`. Use `info` to log each connection. |

`TUNPIVOT_LOCAL=on` also allows the Docker gateway address, which belongs to the host. Set it to `off` when the app must not reach anything outside the tunnel. The proxy stays allowed.

## Limits

- **Client identity.** Wirepivot knows clients by address, so all apps behind one sidecar share a label and rules. On the gateway's host, give each app its own sidecar with a fixed `ipv4_address` to route them separately. Sidecars on another host share that host's address.
- **Restarts.** If the tunpivot container restarts, Docker detaches the apps that share its network. `depends_on` with `restart: true` restarts them under Compose. Inside the container, tunpivot restarts the tunnel by itself and keeps blocking traffic in the meantime.
- **Placeholder addresses.** A tunnel restart forgets which name each placeholder address stood for. Apps that cache DNS for a long time reconnect after their cache expires.
- **Gateway address changes.** With Docker's resolver, tunpivot looks up the gateway every few seconds and follows it to a new address. Elsewhere it uses the address found at startup.
- **TCP only.** Wirepivot does not carry UDP. Games, voice calls, WireGuard and BitTorrent DHT or uTP do not work.
- **Containers only.** tunpivot routes Linux containers, including under Docker Desktop. It does not route programs running directly on a host. Run them in a container with `--network container:tunpivot` instead.
