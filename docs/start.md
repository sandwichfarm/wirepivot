# Run a gateway

## Install

Download the archive for your OS and architecture from [private releases](https://github.com/sandwichfarm/wirepivot/releases) and verify its checksum. Alternatively, from a checkout use a current stable Rust toolchain, C compiler and CMake.

```sh
cargo build --locked --release
install -m 755 target/release/wirepivot /usr/local/bin/wirepivot
```

For managed exits install [wireproxy v1.1.3](https://github.com/windtf/wireproxy/releases/tag/v1.1.3) at /usr/local/bin/wireproxy. Check its release digest. Run the gateway under a dedicated, unprivileged service account.

## Prepare two exits

Give the service owner-only read access to two distinct WireGuard configurations, for example /etc/wirepivot/ams.conf and /etc/wirepivot/fra.conf. Use mode 0600. Reusing the same peer identity across workers can disrupt an active route.

Each file must define one Interface with a private key, an address and tunnel DNS IPs, and one Peer with a public key, endpoint and a default route. Supply routes for each required address family. Do not include hooks, extra proxy sections, environment substitutions or nested imports. Use simple absolute paths without spaces. Run with a trusted, operator-controlled parent directory.

## Configure and verify

Save this as /etc/wirepivot/gateway.toml. Replace the sample probe URL with an HTTPS service you control that answers GET with status 204 from both exits. The sample trusts local clients to send hostnames. Read [egress controls](./security.md) first on shared hosts.

<<< ../examples/wirepivot.toml

```sh
wirepivot check /etc/wirepivot/gateway.toml
wirepivot serve /etc/wirepivot/gateway.toml
```

Check validates settings and runs the upstream config check for each managed exit. Serve keeps the listener open during warmup. Wait for successful probes, then try these in a second terminal.

```sh
curl --proxy socks5h://127.0.0.1:1080 https://example.org/
curl --proxy http://127.0.0.1:1080 https://example.org/
```

The first command sends the hostname through SOCKS. The second uses CONNECT for HTTPS. If no exit is ready the client receives an error. Monitor the [admin console](./admin.md) for the actual route state.

## Existing wireproxies

Keep worker lifecycle and keys outside the gateway by omitting wg_config. Replace the sample probe URL and addresses.

<<< ../examples/external.toml

Set `auth_file` only for workers that require username and password authentication. Use a protected network and configure each external worker to route all requests and destination DNS through its tunnel.
