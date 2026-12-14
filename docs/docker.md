# Containers

The example uses a single unprivileged container with a managed worker for each WireGuard file. Application containers on the internal network reach **wireproxy:1080**. No proxy or admin port is published on the host. A separate network lets workers reach VPN peers.

1. Authenticate to the private GitHub Container Registry package. Copy the following files into a working directory as compose.yaml and config/gateway.toml.
2. Place two WireGuard files under config. Create config/clients.auth containing a username and strong password separated by a colon. Make the secrets readable only by UID 65532, with mode 0600. The directory must also be traversable by this user.
3. Replace the probe URL. Adjust both the subnet and client CIDR to fit your network. Only attach trusted clients. Consider pinning the image by digest.
4. Run docker compose up -d. Attach the application service to the proxies network and configure its proxy client for SOCKS5 with remote DNS and those credentials.

## Connect from another device

1. Configure the [gateway listener](./config.md#listener). For a container, use `listen = "0.0.0.0:1080"` inside the container, set `client_auth` and limit `clients` to the trusted source CIDRs the gateway sees. Restart after changing these settings. A loopback listener stays local even if you publish its port.
2. For another service on the same Compose network, use the service name and internal port, such as `wireproxy:1080`. For a LAN client, publish the proxy port on the host’s LAN interface. For example, add this under the Compose service and replace the example IP with the host's LAN IP.

   ```yaml
   ports:
     - "192.0.2.10:3128:1080"
   ```

3. Restrict access to trusted devices and keep the admin port private. Proxy authentication sends credentials in cleartext. Use a protected network. Recreate the service with `docker compose up -d`.
4. In the [admin console](./admin.md#choose-the-client-endpoint), save the address for your clients. In this example LAN clients use `192.0.2.10:3128`. Saving this address only changes what the console displays and copies.
5. Check that an exit is healthy. From the client device, configure SOCKS5 or HTTP CONNECT with the saved endpoint and the credentials from `client_auth`. Test an HTTPS request to a permitted destination. If the connection is refused, check the listener and host port mapping first.

## Compose

<<< ../compose.yaml

## Gateway configuration

<<< ../examples/container.toml

For apps without proxy settings, [route the whole app](./tunpivot.md) through a tunpivot sidecar. For a separate Compose project, declare proxies as an external network in that project. If an app must have no direct Internet route, attach it only to the internal network and verify its routes. Wirepivot does not enforce host firewall policy.

To run each wireproxy separately, omit `wg_config` and point each `socks` address at a private SOCKS service. Set `auth_file` if that service requires credentials. See [existing wireproxies](./start.md#existing-wireproxies).
