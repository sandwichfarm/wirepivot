# wirepivot

A self-hosted Rust gateway for [wireproxy](https://github.com/windtf/wireproxy). Point many clients at one SOCKS5 or HTTP CONNECT address. Each new TCP stream selects a healthy exit: a WireGuard tunnel, or any SOCKS5 proxy such as Tor or I2P. The four modes are round robin, failover, random and random time.

[Website](https://wirepivot.sandwich.farm/) · [Operator guide](https://wirepivot.sandwich.farm/docs/) · [Release downloads](https://github.com/sandwichfarm/wirepivot/releases)

![Admin console with synthetic traffic](site/public/console.png)

## Start locally

Use Linux or macOS with Rust stable, a C compiler and CMake. Install a verified [wireproxy v1.1.3](https://github.com/windtf/wireproxy/releases/tag/v1.1.3) executable for managed exits. For existing workers see [external.toml](examples/external.toml).

1. Copy [wirepivot.toml](examples/wirepivot.toml) to a private directory. Set the executable and WireGuard file paths. Give each worker a distinct identity and a loopback port. Protect secret files with mode 0600.
2. Replace the example health URL with an HTTPS endpoint under your control returning 204 through each tunnel. Set a second independent endpoint where possible.
3. Build, validate and serve under a dedicated unprivileged user.

```sh
cargo build --locked --release
target/release/wirepivot check /etc/wirepivot/gateway.toml
target/release/wirepivot serve /etc/wirepivot/gateway.toml
```

Wait for successful checks, then use a client such as `curl --proxy socks5h://127.0.0.1:1080 https://example.org/`. See [container usage](docs/docker.md) for a Compose network example. To send every TCP connection of a container through the gateway without proxy settings, add the [tunpivot sidecar](docs/tunpivot.md). Exits can also be Tor, I2P or other SOCKS5 proxies, either in rotation or reserved for names such as `.onion` and `.i2p`. See [Tor, I2P and other networks](docs/networks.md).

A failed exit stops receiving new streams once detected. Established TCP streams cannot migrate, and client software must reconnect if the original route breaks. All-down means refusal. There is no direct-to-target fallback. UDP and ordinary HTTP forwarding are unsupported.

## Operate safely

Bind locally by default. Require authentication, approved CIDRs and a protected network for remote clients. Proxy credentials are plaintext on the first hop. Apply destination policy at VPN egress, especially for remote DNS. The optional [admin console](docs/admin.md) has a separate loopback listener and in-memory browser token. With the console enabled, you can [add exits in the browser](docs/admin.md#manage-exits) or set `WIREPIVOT_WEB_EXITS=false` to require startup exits. Review the [security notes](docs/security.md) before deployment.

## Development

- Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`.
- Use Node 24 and `npm ci`. Run `npm run admin` after console edits and commit the regenerated assets to keep native builds independent of Node. Run `npm run site && npm test` to build and check the landing page and VitePress guide.
- Point WIREPROXY at an absolute path for the verified upstream executable. Install OpenSSL 3, Python 3 and Playwright Chromium. Set OPENSSL to the OpenSSL 3 executable on macOS. Run `TEST_BROWSER=1 python3 tests/tunnels.py` after `cargo build`. The harness creates disposable WireGuard keys, local peers and HTTPS probes.
- Install cargo-llvm-cov and the llvm-tools-preview Rust component for `scripts/coverage.sh`. The coverage report combines Rust tests and subprocesses, including the executable.
- Run `npm run test:admin` for the instrumented console scenarios. The browser suite checks all statements, branches, functions and lines in the authored JavaScript. The template is exercised by browser journeys.
- Run `tests/inputs.sh` to check binary and image release decisions in a temporary Git repository. The website tests include simulated deployment retries and credential failures.
- The Gateway workflow has an optional `soak` input. Set it to exercise 10,000 fresh streams through the local two-peer lab, or run `WIREPIVOT_PAIRS=5000 python3 tests/tunnels.py` with the same prerequisites. Batches of 24 streams use 12 concurrent clients. The default 200 ms pause between batches is configurable via WIREPIVOT_BATCH_DELAY. The test checks stability and distribution.
