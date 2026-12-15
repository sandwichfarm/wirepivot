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

## Choose the client endpoint

Open **Overview → Client endpoint → Edit**. If there is no suggested address, choose **Set address**. Enter the hostname or IP and port your clients use, such as `proxy.example.org:3128` or `[2001:db8::10]:1080`. Select **Save endpoint**. The overview now copies that address. Choose **Use automatic** and save to clear the override.

The **Listen address** comes from the gateway’s `listen` setting. Automatic mode uses that address for a specific bind. For a wildcard bind, it suggests an address only when exactly one active, non-loopback, non-link-local IP matches the listener’s address family. With several candidates, choose the network your clients use. A loopback listener accepts connections only from its own host or network namespace.

A container sees its own interfaces. It cannot reliably infer the host’s LAN address, forwarded port or DNS name. Saving the client endpoint updates the admin state file without changing the listener, publishing ports or restarting workers. See [Connect from another device](./docker.md#connect-from-another-device) to make the proxy reachable.

## Manage exits

When the console is enabled, **Exits → Add exit** is available by default. You can start with an empty pool. The gateway refuses proxy requests until an exit passes its health checks.

- For WireGuard, configure the trusted `wireproxy` executable at startup. Choose a unique loopback address and port and paste one complete profile. Include numeric tunnel DNS, a single peer and a default route.
- For an external SOCKS5 worker, enter its address. Pick a **Network** preset for Tor, I2P or FIPS to fill the usual address and send that network's names, such as `*.onion`, to a pool of their own. See [Tor, I2P and other networks](./networks.md). Leave credentials blank for a proxy that accepts unauthenticated connections. Otherwise enter `username:password` with a password of 12–255 printable ASCII characters without spaces.
- Exits from TOML or `WIREPIVOT_EXITS` appear as **Startup**. Change their definitions at the source. You can edit or remove **Admin** exits here. Leave the secret blank when editing to keep it. Select **Remove saved credentials** to switch to unauthenticated SOCKS5. When changing the address of an authenticated worker, enter fresh credentials or explicitly remove them.

### Import WireGuard profiles

**Exits → Import profiles** takes one or more `.conf` files, or a provider's `.zip` bundle. You can also drop them anywhere on the Exits page. Profiles are read in the browser. Nothing is sent until you confirm.

A dialog lists one row per profile. Each row shows a proposed exit ID, a country and a city, and says where each guess came from:

- **From profile**: a server comment such as Proton's `# NL-FREE#12`, or the endpoint host name, such as `de-fra.prod.surfshark.com`.
- **From file name**: names such as `mullvad-se-sto-wg-001.conf`, `AirVPN_NL-Amsterdam_…conf` or `NordVPN Japan #673.conf`, plus folders inside a zip.
- **Not detected**: fill it in or leave it blank. Country and city are only labels.

Correct any row, or leave one out, then confirm. The country and city fields suggest matches as you type. A profile the gateway would reject is marked and skipped. This covers unsupported settings, a missing default route or numeric DNS, or the same key and peer as another file. Each exit gets a free loopback SOCKS port unless you enter one. All rows are added in one revision, or none are.

One device key may be reused across a provider's servers, as Mullvad does. Two exits are duplicates only when they share both the private key and the peer.

### Add Mullvad relays

**Exits → Browse Mullvad** lists Mullvad's WireGuard relays. Browsing needs no account. Filter by search text, country, city, provider, Mullvad-owned or rented servers, DAITA, 10 Gbps ports and online status. You can hide relays already in the pool, or show only your selection. Sort by relay, location, provider or speed.

- Click a row to select it. Shift-click selects every row between it and the last row you clicked.
- The header checkbox and **Select all shown** select every row that matches the filters. **One per city** picks a single relay per city: Mullvad-owned first, then the fastest. **Invert** and **Clear** act on the rows shown.
- With the list focused, the arrow keys move, Space toggles, Shift+arrow extends the selection, and Ctrl+A or ⌘+A selects every row shown.
- Offline relays, and relays whose hostname is already an exit ID, cannot be selected.

Choose a WireGuard key, then **Add**:

- **Reuse the key of an existing Mullvad exit.** The new exits share that exit's private key and tunnel address. No account number is needed, and no device is added. Any exit whose profile uses Mullvad's DNS, `10.64.0.1`, counts, including imported ones.
- **Use a key you already have.** Paste the private key and tunnel address of a device that is already on your account, or **Load config** to read both from a WireGuard config downloaded from mullvad.net. No account number is needed, and no device is added, so this works when the account has no free device slot. The gateway accepts only a valid WireGuard key and an address list with at least one IPv4 network. It cannot check that the key belongs to your account: if it does not, the new exits stay down.
- **Register a new device.** Enter your account number and optionally **Check** it, which shows when the account expires and how many devices it has. On **Add**, the gateway creates a key pair, registers the public key as a new device, and writes one profile per relay. If the exits are refused, the device is removed again.

Each relay becomes an exit named after its hostname, labelled with its country and city, with a free loopback SOCKS port. All are added in one revision, or none are. A new device can take a minute to reach every relay, so its exits may show as down at first.

**The account number is kept in memory only.** It lives in the dialog while it is open, and closing the dialog, leaving the page or signing out forgets it. The console never writes it to browser storage, the URL or a form. The gateway forwards it to `api.mullvad.net` for the one request that needs it, and never saves or logs it. The device's private key is created on the gateway. It is saved in each exit's profile in the state file, like any imported profile, and is never sent to the browser. A key you paste travels from the browser to the gateway once, is saved the same way, and is never sent back.

If **Check** shows every device slot in use, the message links to the option that needs no slot: the key of an existing Mullvad exit if there is one, otherwise a key you already have.

### Change the country or city

Select an **Admin** exit and click its flag, country or city in the header. Type to filter, then press Enter to save or Escape to cancel. An empty value clears the label. Label changes restart nothing.

Saving an exit validates the combined pool and updates the state file atomically. The gateway keeps accepting connections throughout. Exits you did not change keep their workers, health history and streams. A changed or removed exit stops taking new assignments at once, lets its streams finish for up to `drain_seconds`, then closes the rest and stops its worker. A label-only edit restarts nothing. A new managed worker starts after any draining managed worker has stopped, so a WireGuard identity never runs twice. With the experimental **Seamless exit changes** setting (Configuration → Health & limits), an exit whose profile moves to another key or server switches make-before-break. The old tunnel keeps its streams and takes new connections until the new one is ready, so the exit never stops accepting connections. The exit's page says **Changing tunnels** meanwhile. An open stream can't move to the new tunnel. It stays on the old one until it ends or the drain closes it, so set a long `drain_seconds` if streams must never be cut. New workers must pass their health checks. Removing the last exit leaves the console available. Restarting the gateway or redeploying its container still closes every stream, so group exit edits and schedule restarts when clients can reconnect.

**Protect the state file and its backups as secrets.** It now contains any profiles and credentials entered in the console, in plaintext, alongside policy. Use an owner-only directory on persistent storage. The API never returns saved credentials. Anyone with the admin token can choose where traffic exits. Only grant it to trusted operators.

To prevent web edits, set `web_exits = false` under `[admin]` or set `WIREPIVOT_WEB_EXITS=false` and restart. Supply at least one startup exit. Stored admin exits remain on disk and are ignored until editing is enabled again. The console still supports monitoring, draining and routing policy.

## Monitor and drain

Overview shows active streams, readiness, throughput and recent checks. The chart samples every five seconds. The pool table shows up to an hour of probe results. Grey bars have no data. Select an exit to run an immediate check, drain it or resume it. A drained exit takes no new streams and goes cold. In a warm pool, the next cold exit takes its place. Open streams get up to `drain_seconds` to finish, then close. Resuming within that window keeps them if the exit goes warm again, which it does unless the warm pool is already full. The exit then shows **Drained** and stays out of rotation until you resume it or the gateway restarts. The last ready exit cannot be drained.

## Change policy

Edit the rotation strategy and its schedule, the warm pool, rotation order, enabled exits, thresholds and connection limits. Schedule bounds accept durations such as 45s, 10m or 1h30m. With more than 8 exits, the order list adds a filter, Warm/Cold/Off tabs, move to top and bottom, and a position you can click and type. The overview folds cold exits into one row. Edits on the **Pools**, **Rules** and **Configuration** pages go into one draft, and the save bar on each of them counts the unsaved changes. Configuration holds the gateway's **Health & limits** and **Review**, where you check the diff before applying. A successful update writes a new revision to disk and changes routing for new connections. Review rollback restores the previous settings as a new revision within the current session. A stale revision must be refreshed before saving.

**Pools** lists the pools, or one _All exits_ group when there are none. The selected pool has tabs for Rotation, Selection, Warm pool, Health checks and Exits, and the chosen tab stays open as you switch pools. **Selection** chooses [exit order, location diversity or speed](./routing.md#exit-selection). Location diversity warns when exits lack a city or country, or are all in one place, and says what it falls back to. Speed shows each exit's last result, and the Exits tab shows it beside each exit. Creating the first pool moves every exit into it and makes it the default route. Each pool has its own strategy, warm limit, health thresholds and probe targets, and its member order. Without pools, health checks are the gateway's settings under Configuration → Health & limits. Move an exit between pools from its row on the Exits tab. A pool can be deleted once it is empty and no rule uses it. **Rules** edits the ordered rule list and the default route, shows how many connections each rule matched since it last changed, and tests where a destination would go under the draft without sending anything.

## Clients

**Clients** lists each address that has connected since the gateway started, with open sessions first and then the most recently seen. Each row shows the open sessions or when the client was last seen. It also shows connections, blocked connections, bytes relayed, the rule that routed its latest connection, and the draft rules that name it. Counts are kept in memory and start again when the gateway restarts. The gateway forgets the least recently seen idle client once it knows 512.

The proxy has one shared credential, so the gateway can tell clients apart only by address. Clients behind NAT, or in containers that reach the gateway through a bridge, share one address.

Select the pencil to label an address, such as `laptop`. Labels are saved to the admin state file at once, outside the policy revision, and a labelled client stays listed after a restart. Clear the name and save to remove a label. Names are up to 32 characters and unique. Select **Rule** to start a rule that matches that client. In the rule editor, **Known clients** adds a client's address in one click, whether or not it has a label. Rules always store addresses. A label only changes how the address is shown, so renaming or removing one never changes routing.

A persisted policy takes precedence over startup policy and tuning. Existing order and disabled settings follow exit IDs. New IDs go at the end. Keep at least one enabled exit when the pool is nonempty.

## Health and API

GET /readyz returns 200 when at least one enabled exit is healthy, otherwise 503. It is local and does not require a token. GET /api/status, POST /api/change, POST /api/exits, POST /api/endpoint, POST /api/clients, POST /api/policy and POST /api/route require a bearer token. Mutations use JSON. Do not publish this port. Activity includes the most recent 128 state transitions and administration events, without request destinations.

`GET /api/status` returns the effective `endpoint`, the configured override `client_endpoint`, the `automatic_endpoint`, `listen`, `loopback` and `local_ips`. The automatic and effective addresses can be null when a choice is required. Send `{"previous":"","value":"proxy.example.org:3128"}` to `POST /api/endpoint` with the last observed override as `previous`. An empty `value` restores automatic selection. A concurrent change returns 409.

`clients` in the status lists each client's `address`, label `name`, open `sessions`, `connections`, `blocked`, `bytes`, `first` and `last` seen (Unix seconds, 0 if not seen since start), and the `route` rule name of its latest connection (empty for the default route). Send `{"address":"10.0.0.5","name":"laptop"}` to `POST /api/clients` to set a label, or an empty `name` to remove it. An invalid or duplicate name returns 422.
