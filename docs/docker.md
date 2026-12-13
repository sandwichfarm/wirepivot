# Containers

The example uses a single unprivileged container with a managed worker for each WireGuard file. Application containers on the internal network reach **wireproxy:1080**. No proxy or admin port is published on the host. A separate network lets workers reach VPN peers.

1. Authenticate to the private GitHub Container Registry package. Copy the following files into a working directory as compose.yaml and config/gateway.toml.
2. Place two WireGuard files under config. Create config/clients.auth containing a username and strong password separated by a colon. Make the secrets readable only by UID 65532, with mode 0600. The directory must also be traversable by this user.
3. Replace the probe URL. Adjust both the subnet and client CIDR to fit your network. Only attach trusted clients. Consider pinning the image by digest.
4. Run docker compose up -d. Attach the application service to the proxies network and configure its proxy client for SOCKS5 with remote DNS and those credentials.

## Compose

<<< ../compose.yaml

## Gateway configuration

<<< ../examples/container.toml

For a separate Compose project, declare proxies as an external network in that project. If an app must have no direct Internet route, attach it only to the internal network and verify its routes. Wirepivot does not enforce host firewall policy.

To run each wireproxy separately, omit `wg_config` and point each `socks` address at a private SOCKS service. Set `auth_file` if that service requires credentials. See [existing wireproxies](./start.md#existing-wireproxies).
