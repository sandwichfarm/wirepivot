"""Local two-peer WireGuard lab. Only synthetic identities, no external traffic."""

import base64
import concurrent.futures
import contextlib
import http.client
import json
import os
from pathlib import Path
import signal
import socket
import socketserver
import ssl
import subprocess as sp
import tempfile
import threading
import time

SSL = os.environ.get("OPENSSL", "openssl")
WP = os.environ.get("WIREPROXY", "wireproxy")
BIN = os.environ.get("WIREPIVOT", "target/debug/wirepivot")
HOST = "127.0.0.1"
IP = "10.88.0.1"
TOKEN = "sample-local-admin-token-for-testing-only"
ACCOUNT = "1234567890123456"


def port(kind=socket.SOCK_STREAM):
    with socket.socket(type=kind) as s:
        s.bind((HOST, 0))
        return s.getsockname()[1]


def keypair():
    key = sp.check_output([SSL, "genpkey", "-algorithm", "X25519", "-outform", "DER"])
    pub = sp.check_output(
        [SSL, "pkey", "-inform", "DER", "-pubout", "-outform", "DER"], input=key
    )
    return [base64.b64encode(k[-32:]).decode() for k in (key, pub)]


def issue(tmp):
    ca = tmp / "ca.pem"
    cert = tmp / "server.pem"

    def run(*args):
        sp.run([SSL, *args], check=True, cwd=tmp, stderr=sp.DEVNULL)

    run(
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=lab",
        "-days",
        "1",
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
    )
    run(
        "req",
        "-new",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-subj",
        "/CN=lab",
        "-keyout",
        "leaf.key",
        "-out",
        "leaf.csr",
    )
    (tmp / "extensions").write_text(
        f"subjectAltName=IP:{IP},IP:{HOST}\nextendedKeyUsage=serverAuth\n"
    )
    run(
        "x509",
        "-req",
        "-in",
        "leaf.csr",
        "-CA",
        "ca.pem",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-out",
        "server.pem",
        "-days",
        "1",
        "-extfile",
        "extensions",
    )
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, tmp / "leaf.key")
    return ctx, ca


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(4)
        except sp.TimeoutExpired:
            proc.kill()
            proc.wait()


class TestServer(socketserver.ThreadingTCPServer):
    # Accept a full client burst even while Python is starting handler threads.
    request_queue_size = 128
    daemon_threads = True


class Origin(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(4 if self.server.tls else 180)
        if self.server.tls:
            with self.server.tls.wrap_socket(self.connection, server_side=True) as conn:
                # Exit a serves a download for speed tests. Exit b only answers probes.
                if b"/speed" in conn.recv(4096) and self.server.label == b"a":
                    conn.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                    conn.sendall(bytes(1_200_000))
                    return
                conn.sendall(
                    (b"HTTP/1.0" if self.server.label == b"b" else b"HTTP/1.1")
                    + b" 204 No Content\r\nConnection: close\r\n\r\n"
                )
        else:
            for data in self.rfile:
                self.wfile.write(self.server.label + data)


def reply(status, body=None, head=""):
    data = b"" if body is None else json.dumps(body).encode()
    return (
        f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{head}"
        f"Content-Length: {len(data)}\r\nConnection: close\r\n\r\n"
    ).encode() + data


def relay(host, n, **extra):
    return {"hostname": host, "type": "wireguard", "country_code": host[:2],
            "country_name": "Lab", "city_code": host[3:6], "city_name": "Lab City",
            "provider": "Lab", "owned": True, "active": True, "daita": False,
            "network_port_speed": 10, "ipv4_addr_in": f"192.0.2.{n}",
            "pubkey": base64.b64encode(bytes([n]) * 32).decode(), **extra}


class Mullvad(socketserver.StreamRequestHandler):
    """Stands in for api.mullvad.net. Tests queue raw replies in `script`."""

    def handle(self):
        srv = self.server
        with srv.tls.wrap_socket(self.connection, server_side=True) as conn:
            conn.settimeout(4)
            data = b""
            while b"\r\n\r\n" not in data:
                data += conn.recv(4096)
            head, body = data.split(b"\r\n\r\n", 1)
            lines = head.decode().split("\r\n")
            method, path, _ = lines[0].split(" ")
            headers = {k.lower(): v.strip() for k, v in (l.split(":", 1) for l in lines[1:])}
            while len(body) < int(headers["content-length"]):
                body += conn.recv(4096)
            srv.seen.append((method, path, headers.get("authorization"), body.decode()))
            parts = srv.script.pop(0) if srv.script else self.default(method, path, body)
            for part in parts if isinstance(parts, list) else [parts]:
                conn.sendall(part)
                time.sleep(0.05)

    def default(self, method, path, body):
        if path == "/www/relays/wireguard/":
            return reply(200, [
                relay("se-sto-wg-001", 1, owned=False, active=False, daita=True),
                relay("de-fra-wg-005", 2),
                relay("nl-ams-wg-002", 3),
                relay("se-sto-ovpn-001", 4, type="openvpn"),
                relay("Bad Host", 5),
                relay("xx-bad-wg-001", 6, pubkey="short"),
                relay("xx-bad-wg-002", 7, ipv4_addr_in="2001:db8::1"),
            ])
        if path == "/auth/v1/token":
            if json.loads(body)["account_number"] != ACCOUNT:
                return reply(400, {"code": "INVALID_ACCOUNT", "error": "Bad account"})
            return reply(200, {"access_token": "lab-access-token", "expiry": "2999-01-01T00:00:00Z"})
        if path == "/accounts/v1/accounts/me":
            return reply(200, {"id": "x", "expiry": "2999-01-01T00:00:00+00:00", "max_devices": 5})
        if path == "/accounts/v1/devices" and method == "GET":
            return reply(200, [{"name": "Calm Koala"}, {"id": "nameless"}])
        if path == "/accounts/v1/devices":
            return reply(201, {"id": "dev-1", "name": "Brave Otter",
                               "pubkey": json.loads(body)["pubkey"],
                               "ipv4_address": "10.64.0.2/32",
                               "ipv6_address": "fc00:bbbb:bbbb:bb01::2/128"})
        return reply(204)


def until(check, timeout=22):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            if check():
                return
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(0.15)
    raise AssertionError("condition timed out")


def preflight(tmp):
    """Startup must fail closed on invalid files and occupied ports."""
    missing = tmp / "missing"
    cfg = tmp / "invalid.toml"

    def rejects(*args):
        result = sp.run([BIN, *args], stdout=sp.PIPE, stderr=sp.PIPE, timeout=5)
        assert result.returncode == 1, (args, result.returncode)
        assert TOKEN.encode() not in result.stderr

    rejects()
    rejects("check")
    rejects("check", missing)
    rejects("unknown", cfg)
    with socket.socket() as listener:
        listener.bind((HOST, 0))
        listener.listen()
        occupied = listener.getsockname()[1]
        admin = f'[admin]\nlisten="{HOST}:{occupied}"\ntoken_file="{tmp}/token"\nstate_file="{tmp}/invalid.json"\n'
        base = f'listen="{HOST}:{port()}"\nallow_anonymous=true\nprobe_urls=["https://{IP}/"]\n'
        exit1 = f'[[exits]]\nid="a"\nsocks="{HOST}:{port()}"\n'
        (tmp / "token").write_text(TOKEN)
        for config in [
            base,
            base + f'client_auth="{missing}"\n' + exit1,
            base + f'probe_ca="{missing}"\n' + exit1,
            base + exit1 + f'auth_file="{missing}"\n',
            base + admin + exit1,
            f'listen="{HOST}:{occupied}"\nallow_anonymous=true\nprobe_urls=["https://{IP}/"]\n'
            + exit1,
        ]:
            cfg.write_text(config)
            rejects("serve", cfg)
        for api in ["http://api.example/", "/relative", "not a uri", "https://user@api.example"]:
            cfg.write_text(base + admin + f'mullvad_api="{api}"\n' + exit1)
            rejects("check", cfg)
        (tmp / "token").unlink()
        cfg.write_text(base + admin + exit1)
        rejects("check", cfg)
        (tmp / "invalid.json").write_text("{}")
        rejects("check", cfg)
    print("invalid startup and occupied ports rejected")


def admission(tmp):
    """Test local admission limits with a low descriptor budget in the child only."""
    import resource

    def constrain():
        resource.setrlimit(resource.RLIMIT_NOFILE, (48, 48))

    auth = tmp / "login"
    auth.write_text("client:fixture-password")
    for allowed, capacity, attempts in [
        ("192.0.2.0/24", 16, 1),
        ("127.0.0.1/32", 1, 2),
        ("127.0.0.1/32", 96, 60),
    ]:
        endpoint = port()
        cfg = tmp / "external.toml"
        cfg.write_text(f'''listen = "{HOST}:{endpoint}"
client_auth = "{auth}"
clients = ["{allowed}"]
probe_urls = ["https://{IP}/ready"]
drain_seconds = 0
[tuning]
total = {capacity}
limit = {capacity}
[[exits]]
id="remote-1"
socks="{HOST}:{port()}"
auth_file="{auth}"
''')
        with contextlib.ExitStack() as stack:
            proc = sp.Popen(
                [BIN, "serve", str(cfg)],
                preexec_fn=constrain,
                env=dict(os.environ, TOKIO_WORKER_THREADS="2"),
            )
            stack.callback(stop, proc)
            sockets = []

            def opened():
                assert proc.poll() is None
                sockets.append(
                    stack.enter_context(
                        socket.create_connection((HOST, endpoint), timeout=2)
                    )
                )
                return True

            until(opened, 5)
            for _ in range(attempts - 1):
                opened()
            if attempts <= 2:
                assert sockets[-1].recv(1) == b""
            else:
                time.sleep(0.25)
                for sock in sockets:
                    sock.close()
                time.sleep(0.3)
                assert opened()
                sockets[-1].sendall(b"\x05\x01\x02")
                assert sockets[-1].recv(2) == b"\x05\x02"
            proc.send_signal(signal.SIGINT)
            assert proc.wait(5) == 0
    print("client ACL, connection limit, low-descriptor recovery passed")


def exercise(tmp, stack):
    ctx, ca = issue(tmp)
    proxy, api = port(), port()
    mullvad = TestServer((HOST, 0), Mullvad)
    mullvad.tls, mullvad.script, mullvad.seen = ctx, [], []
    stack.callback(mullvad.server_close)
    stack.callback(mullvad.shutdown)
    threading.Thread(target=mullvad.serve_forever, daemon=True).start()
    mullvad_api = f'mullvad_api = "https://{HOST}:{mullvad.server_address[1]}"\n'
    token = tmp / "token"
    token.write_text(TOKEN)
    cfg = tmp / "wirepivot.toml"
    config = f'''listen = "{HOST}:{proxy}"
wireproxy = "{Path(WP).absolute()}"
drain_seconds = 1
clients = ["127.0.0.1/32"]
allow_anonymous = true
allow_private = ["{IP}/32"]
probe_urls = ["https://{IP}:8443/ready"]
probe_ca = "{ca}"
[tuning]
interval = 2
timeout = 1
[admin]
listen = "{HOST}:{api}"
token_file = "{token}"
state_file = "{tmp}/state.json"
''' + mullvad_api
    servers = []

    def launch(*args):
        proc = sp.Popen(args, stderr=sp.DEVNULL if args[0] == WP else None)
        stack.callback(stop, proc)
        return proc

    for name in ["a", "b"]:
        priv, pub = keypair()
        other, peer = keypair()
        udp = port(socket.SOCK_DGRAM)
        client = tmp / (name + ".conf")
        client.write_text(f"""[Interface]
Address = 10.88.0.2/32
PrivateKey = {priv}
DNS = {IP}
[Peer]
PublicKey = {peer}
AllowedIPs = 0.0.0.0/0
Endpoint = 127.0.0.1:{udp}
""")
        upstream = tmp / (name + "-peer.conf")
        contents = f"""[Interface]
Address = {IP}/32
PrivateKey = {other}
ListenPort = {udp}
[Peer]
PublicKey = {pub}
AllowedIPs = 10.88.0.2/32
"""
        for listener, tls in [(8443, ctx), (8888, None)]:
            srv = TestServer((HOST, 0), Origin)
            srv.tls = tls
            srv.label = name.encode()
            stack.callback(srv.server_close)
            stack.callback(srv.shutdown)
            threading.Thread(target=srv.serve_forever, daemon=True).start()
            contents += f"""[TCPServerTunnel]
ListenPort = {listener}
Target = 127.0.0.1:{srv.server_address[1]}
"""
        upstream.write_text(contents)
        servers.append(launch(WP, "-s", "-c", str(upstream)))
        config += f'''[[exits]]
id="{name}"
socks="{HOST}:{port()}"
wg_config="{client}"
'''
    cfg.write_text(config)
    sp.run([BIN, "check", str(cfg)], check=True)
    service = launch(BIN, "serve", str(cfg))

    def request(path="status", data=None, code=200, token=TOKEN):
        c = http.client.HTTPConnection(HOST, api, timeout=3)
        c.request(
            "POST" if data else "GET",
            "/api/" + path,
            json.dumps(data) if data else None,
            {"Authorization": "Bearer " + token, "Content-Type": "application/json"},
        )
        r = c.getresponse()
        b = r.read()
        c.close()
        assert r.status == code, (r.status, code)
        return json.loads(b) if b else None

    def ready(n):
        def check():
            assert service.poll() is None
            # Degraded exits still take new connections.
            routable = ("Ready", "Degraded")
            return sum(e["state"] in routable for e in request()["exits"]) == n

        try:
            until(check)
        except AssertionError:
            print(request()["events"])
            raise

    def connect(http=False, fail=False):
        s = socket.create_connection((HOST, proxy), timeout=7)
        f = s.makefile("rb")
        if http:
            s.sendall(
                f"CONNECT {IP}:8888 HTTP/1.1\r\nHost: {IP}:8888\r\n\r\nhello\n".encode()
            )
            assert b"200" in f.readline()
            assert f.readline() == b"\r\n"
        else:
            s.sendall(b"\x05\x01\x00")
            assert f.read(2) == b"\x05\x00"
            s.sendall(
                b"\x05\x01\x00\x01" + socket.inet_aton(IP) + (8888).to_bytes(2, "big")
            )
            reply = f.read(10)
            assert reply[:2] == (b"\x05\x01" if fail else b"\x05\x00"), reply
            if fail:
                s.close()
                return
            s.sendall(b"hello\n")
        answer = f.readline()
        assert answer[1:] == b"hello\n", answer
        return s, f, answer[:1]

    def once(http=False):
        s, f, x = connect(http)
        s.close()
        f.close()
        return x

    def check_admin(path, code, headers=None):
        c = http.client.HTTPConnection(HOST, api, timeout=3)
        c.request("GET", path, headers=headers or {})
        response = c.getresponse()
        assert response.status == code
        response.read()
        c.close()

    ready(2)
    # Force a rename failure. The rejected policy must never become live.
    state = tmp / "state.json"
    state.mkdir()
    original = request()["policy"]
    request("policy", dict(original, policy="random"), 500)
    assert request()["policy"] == original
    address_change = {"previous": "", "value": "proxy.example.org:3128"}
    request("endpoint", address_change, 500)
    assert request()["client_endpoint"] == ""
    request("clients", {"address": HOST, "name": "runner"}, 500)
    assert request()["clients"] == []
    state.rmdir()
    check_admin("/readyz", 200)
    check_admin("/api/status", 403, {"Origin": "https://elsewhere.invalid"})
    check_admin("/", 403, {"Host": "example.org"})
    for asset in ("/", "/app.js", "/app.css", "/app.svg"):
        check_admin(asset, 200)
    request("change", {"action": "unknown", "id": "a"}, 400)
    request("change", {"action": "resume", "id": "bad"}, 404)
    request("change", {"action": "probe", "id": "a"})
    request("change", {"action": "probe"})
    request("policy", dict(request()["policy"], disabled=["a", "b"]), 422)
    # The rule tester checks a draft policy without sending anything.
    draft = dict(
        request()["policy"],
        rules=[dict(name="Onions", hosts=["*.onion"], to="block")],
    )
    probe_route = dict(policy=draft, host="x.onion", port=80, client=None)
    assert request("route", probe_route)["rule"] == 0
    assert request("route", dict(probe_route, host="example.org"))["rule"] is None
    request("route", dict(probe_route, policy=dict(draft, default_route="block")), 422)
    print("both tunnels ready", flush=True)
    request(token="invalid", code=401)
    if os.environ.get("TEST_BROWSER"):
        sp.run(["node", "tests/console.mjs", str(api)], check=True)
    s, f, label = connect()
    assert label == b"a" and once(True) == b"b"
    pairs = int(os.getenv("WIREPIVOT_PAIRS", "12"))
    started = time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(12) as executor:
        labels = []
        for i in range(0, pairs, 12):
            labels.extend(executor.map(once, [False, True] * min(pairs - i, 12)))
            if pairs > 12:
                if i % 600 == 0:
                    print(f"Completed {len(labels)} streams", flush=True)
                time.sleep(float(os.getenv("WIREPIVOT_BATCH_DELAY", "0.20")))
        assert labels.count(b"a") == labels.count(b"b") == pairs
    print(
        f"{pairs * 2} new streams in {time.monotonic() - started:.2f}s, {pairs} per exit",
        flush=True,
    )
    # Random with a schedule spreads new streams and closes each one after its lifetime.
    policy = request()["policy"]
    policy["policy"] = "random"
    policy["tuning"].update(schedule=True, min=1, max=1)
    request("policy", policy)
    assert once() != once()
    held, reader, _ = connect()
    opened = time.monotonic()
    assert reader.read(1) == b""
    assert time.monotonic() - opened >= 0.9
    reader.close()
    held.close()
    policy = request()["policy"]
    slow = stack.enter_context(socket.create_connection((HOST, proxy), timeout=7))
    slow.sendall(b"\x05")
    policy["tuning"].update(idle=1, schedule=False)
    request("policy", policy)
    idle, reader, _ = connect()
    assert reader.read(1) == b""
    reader.close()
    idle.close()
    assert slow.recv(1) == b""
    policy = request()["policy"]
    policy["tuning"]["idle"] = 300
    policy["policy"] = "failover"
    request("policy", policy)
    request("policy", policy, 409)
    health = lambda i: request()["exits"][i]["state"]
    request("change", {"action": "drain", "id": "b"})
    assert health(1) == "Drained"
    request("change", {"action": "drain", "id": "a"}, 409)
    # A resumed exit warms up again before it takes connections.
    request("change", {"action": "resume", "id": "b"})
    ready(2)
    request("change", {"action": "drain", "id": "a"})
    assert once() == b"b"
    assert request()["active"] == ["b"]
    # The stream left open on the drained exit closes when the drain window ends.
    assert f.readline() == b""
    until(lambda: health(0) == "Drained", 5)
    s.close()
    f.close()
    request("change", {"action": "resume", "id": "a"})
    ready(2)
    # A warm pool of one stops the second worker process and starts it again on demand.
    workers = lambda: len(sp.check_output(["pgrep", "-P", str(service.pid)]).split())
    policy = request()["policy"]
    policy["tuning"]["warm"] = 1
    request("policy", policy)
    until(lambda: [e["state"] for e in request()["exits"]] == ["Ready", "Cold"], 10)
    until(lambda: workers() == 1, 10)
    assert once() == b"a"
    policy = request()["policy"]
    policy["tuning"]["warm"] = 0
    request("policy", policy)
    ready(2)
    assert workers() == 2
    # Speed selection tests each exit through its tunnel, one at a time, and
    # then prefers the fastest. Exit b's origin refuses the download.
    original = request()["policy"]
    speed = dict(url=f"https://{IP}:8443/speed", every=60, size=2, prefer="fastest", floor=0)
    tuning = dict(original["tuning"], select="speed", speed=speed)
    request("policy", dict(original, policy="round_robin", tuning=tuning))
    until(lambda: all(e["worker"]["tested"] for e in request()["exits"]), 30)
    speeds = [e["worker"]["speed"] for e in request()["exits"]]
    assert speeds[0] > 0 and speeds[1] is None, speeds
    assert request()["exits"][0]["continent"] is None
    assert [once(), once()] == [b"a", b"a"]
    request("policy", dict(request()["policy"], policy=original["policy"], tuning=original["tuning"]))
    # Force worker restart. The other process keeps serving.
    killed = int(sp.check_output(["pgrep", "-P", str(service.pid)]).split()[0])
    os.kill(killed, signal.SIGKILL)
    ready(1)
    assert once() in [b"a", b"b"]
    ready(2)
    stop(servers[0])
    ready(1)
    assert once() == b"b"
    stop(servers[1])
    ready(0)
    check_admin("/readyz", 503)
    request("policy", request()["policy"], 503)
    connect(fail=True)
    # The long run outlives the one-minute window containing the earlier
    # failed login. With a fresh counter, attempt 31 is the first 429.
    for _ in range(31):
        c = http.client.HTTPConnection(HOST, api, timeout=3)
        c.request("GET", "/api/status")
        result = c.getresponse()
        c.close()
        if result.status == 429:
            break
        assert result.status == 401
    assert result.status == 429
    children = sp.check_output(["pgrep", "-P", str(service.pid)]).split()
    stop(service)
    assert service.returncode == 0

    def stopped():
        return all(
            sp.run(["ps", "-p", pid], stdout=sp.DEVNULL).returncode != 0
            for pid in children
        )

    until(stopped, 3)
    sp.run([BIN, "check", str(cfg)], check=True)
    print(
        "SOCKS5, CONNECT, concurrent streams, drain, policy persistence, outage passed"
    )

    # Bootstrap without exits. Use the same disposable keys after the first
    # gateway has stopped, never alongside another instance of that identity.
    state.unlink()
    bootstrap = config.split("[[exits]]")[0]
    cfg.write_text(bootstrap)
    service = launch(BIN, "serve", str(cfg))
    ready(0)
    check_admin("/readyz", 503)
    assert request()["web_exits"] and request()["exits"] == []

    def edit(action, status=200, revision=None, token=TOKEN, **fields):
        body = {"revision": revision or request()["policy"]["revision"],
                "change": {"action": action, **fields}}
        return request("exits", body, status, token)

    remote = dict(id="external", city="Oslo", country="no", managed=False,
                  socks=f"{HOST}:{port()}", secret="client:example-only-credential")
    edit("add", 401, token="wrong", exit=remote)
    edit("add", 409, revision=88, exit=remote)
    edit("add", 400, exit=dict(remote, auth_file="/some/file"))
    edit("add", 422, exit=dict(remote, secret="bad"))
    state.mkdir()
    edit("add", 500, exit=remote)
    state.rmdir()
    assert request()["exits"] == []
    before = request()
    assert before["listen"] == before["automatic_endpoint"] == f"{HOST}:{proxy}"
    assert before["loopback"] and isinstance(before["local_ips"], list)
    request("endpoint", address_change, 401, "wrong")
    request("endpoint", dict(address_change, value="bad"), 422)
    request("endpoint", address_change)
    request("endpoint", address_change, 409)
    after = request()
    assert after["policy"] == before["policy"]
    assert after["listen"] == before["listen"]
    assert after["endpoint"] == after["client_endpoint"] == address_change["value"]
    # Labels save at once, outside the policy revision.
    request("clients", {"address": HOST, "name": " bad"}, 422)
    request("clients", {"address": HOST, "name": "runner"})
    seen = request()["clients"]
    assert [(c["address"], c["name"]) for c in seen] == [(HOST, "runner")], seen
    assert request()["policy"] == before["policy"]
    # A worker with no credentials must offer only the no-auth method.
    with socket.socket() as upstream:
        upstream.bind((HOST, 0))
        upstream.listen()
        upstream.settimeout(4)
        anonymous = dict(remote, socks=f"localhost:{upstream.getsockname()[1]}")
        del anonymous["secret"]
        edit("add", exit=anonymous)
        with upstream.accept()[0] as peer:
            peer.settimeout(4)
            assert peer.makefile("rb").read(3) == bytes([5, 1, 0])
    assert not request()["exits"][0]["has_credentials"]
    edit("edit", exit=dict(remote, secret=""))
    edit("edit", exit=remote)
    assert request()["exits"][0]["has_credentials"]
    edit("add", 422, exit=remote)
    assert state.stat().st_mode & 0o077 == 0
    assert remote["secret"] not in json.dumps(request())
    edit("edit", 422, exit=dict(remote, socks=f"{HOST}:{port()}", secret=""))
    edit("edit", exit=dict(remote, city="Bergen", secret=""))
    assert request()["exits"][0]["worker"]["city"] == "Bergen"
    assert request()["exits"][0]["has_credentials"]
    edit("edit", 422, exit=remote, clear_credentials=True)
    edit("edit", exit=dict(remote, secret=""), clear_credentials=True)
    assert not request()["exits"][0]["has_credentials"]
    assert remote["secret"] not in state.read_text()
    edit("edit", exit=dict(remote, secret="other:example-other-credential"))
    assert request()["exits"][0]["has_credentials"]
    edit("edit", 422, exit=dict(remote, id="absent"))
    # A proxy for a network's own names gets a pool and a rule in one revision.
    onion = dict(remote, id="onion", socks=f"{HOST}:{port()}", isolate="client")
    del onion["secret"]
    edit("add", 422, exit=onion, route=dict(pool="Main", hosts=["*.onion"]))
    edit("add", exit=onion, route=dict(pool="Tor", hosts=["*.onion"],
                                       rotation=dict(budget=30, timeout=10, interval=20)))
    policy = request()["policy"]
    assert [p["name"] for p in policy["pools"]] == ["Main", "Tor"], policy
    assert policy["pools"][0]["exits"] == ["external"]
    assert policy["pools"][1]["rotation"]["budget"] == 30
    assert policy["rules"][0]["to"] == {"pool": "Tor"}
    assert policy["default_route"] == {"pool": "Main"}
    isolation = {e["worker"]["id"]: e["isolate"] for e in request()["exits"]}
    assert isolation == {"external": "off", "onion": "client"}, isolation
    edit("remove", id="onion")
    managed = dict(id="tunnel", city="Paris", country="fr", managed=True,
                   socks=f"{HOST}:{port()}", secret=(tmp / "a.conf").read_text())
    edit("add", 422, exit=dict(managed, secret=""))
    edit("add", 422, exit=dict(managed, secret="invalid profile"))
    launch(WP, "-s", "-c", str(tmp / "a-peer.conf"))
    edit("add", exit=managed)
    ready(1)
    assert once() == b"a"
    # Back to one implicit group, as the rest of this run expects.
    request("policy", dict(request()["policy"], disabled=["external"],
                           pools=[], rules=[], default_route="default"))
    assert "PrivateKey" not in json.dumps(request())
    # Editing other exits neither interrupts this session nor resets the tunnel.
    def tunnel():
        return next(e for e in request()["exits"] if e["worker"]["id"] == "tunnel")

    held, held_reader, label = connect()
    assert label == b"a"
    first = request()
    oldest = tunnel()["worker"]["history"][-1]
    spare = dict(remote, id="spare", socks=f"{HOST}:{port()}")
    for change in (dict(action="add", exit=spare),
                   dict(action="edit", exit=dict(spare, city="Lyon", secret="")),
                   dict(action="remove", id="spare")):
        edit(**change)
        assert once() == b"a"
        held.sendall(b"ping\n")
        assert held_reader.readline() == b"aping\n"
    assert tunnel()["state"] == "Ready"
    assert tunnel()["worker"]["history"][-1] == oldest
    assert request()["uptime"] >= first["uptime"]
    # A new profile drains the old worker's sessions, then replaces it.
    started = time.monotonic()
    edit("edit", exit=dict(managed, secret=managed["secret"] + "# rotated\n"))
    assert held_reader.read(1) == b""
    assert time.monotonic() - started >= 0.8
    held.close()
    held_reader.close()
    ready(1)
    assert once() == b"a"
    # Moving the only exit's profile to another server. Without handover the
    # new tunnel waits for the old one to stop, so new sessions are refused.
    launch(WP, "-s", "-c", str(tmp / "b-peer.conf"))
    profiles = {b"a": managed["secret"], b"b": (tmp / "b.conf").read_text()}

    def attempt():
        try:
            return once()
        except (AssertionError, OSError):
            return None

    assert '"handover"' not in state.read_text()
    edit("edit", exit=dict(managed, secret=profiles[b"b"]))
    seen = []
    until(lambda: seen.append(attempt()) or seen[-1] == b"b")
    assert None in seen, seen
    ready(1)
    # With the experimental handover on, the switch is make-before-break: the
    # old tunnel keeps its open session and takes every new one until the new
    # tunnel is ready, then drains. A second edit before then keeps the same
    # stand-in. No new session is refused meanwhile.
    policy = request()["policy"]
    request("policy", dict(policy, tuning=dict(policy["tuning"], handover=True)))
    assert '"handover":true' in state.read_text()
    for old, new, edits in ((b"b", b"a", [profiles[b"a"]]),
                            (b"a", b"b", [profiles[b"b"], profiles[b"b"] + "# again\n"])):
        held, held_reader, label = connect()
        assert label == old
        for profile in edits:
            edit("edit", exit=dict(managed, secret=profile))
        seen, handover = [], False
        while new not in seen:
            assert len(seen) < 200, seen
            seen.append(once())
            handover = handover or tunnel()["handover"]
            held.sendall(b"ping\n")
            assert held_reader.readline() == old + b"ping\n"
            time.sleep(0.1)
        assert set(seen) == {old, new} and seen.index(new) > 0 and handover
        held.close()
        held_reader.close()
        until(lambda: tunnel()["worker"]["count"] == 0)
        ready(1)
    # The same key and server cannot overlap, so that edit still waits.
    edit("edit", exit=dict(managed, secret=profiles[b"b"] + "# same\n"))
    assert not tunnel()["handover"]
    ready(1)
    assert once() == b"b"
    policy = request()["policy"]
    request("policy", dict(policy, tuning=dict(policy["tuning"], handover=False)))
    assert '"handover"' not in state.read_text()
    edit("edit", exit=managed)
    ready(1)
    assert once() == b"a"
    assert request()["policy"]["order"] == ["external", "tunnel"]
    edit("edit", 422, exit=dict(managed, managed=False))
    # Imports add several profiles in one revision, or none of them.
    _, other_peer = keypair()
    reused = managed["secret"].replace(
        managed["secret"].split("PublicKey = ")[1].split("\n")[0], other_peer)
    batch = [dict(managed, id="mullvad-a", socks="", secret=reused),
             dict(managed, id="mullvad-b", socks="",
                  secret=(tmp / "b.conf").read_text())]
    revision = request()["policy"]["revision"]
    edit("import", 422, exits=[])
    edit("import", 422, exits=batch + [dict(managed, id="same-peer", socks="")])
    edit("import", 422, exits=[dict(batch[0], id="tunnel")])
    assert request()["policy"]["revision"] == revision
    edit("import", exits=batch)
    assigned = [e["web_socks"] for e in request()["exits"][2:]]
    assert request()["policy"]["revision"] == revision + 1
    assert len(set(assigned)) == 2 and all(a.startswith("127.0.0.1:") for a in assigned)
    assert managed["socks"] not in assigned
    for name in ("mullvad-a", "mullvad-b"):
        edit("remove", id=name)
    # Mullvad: the gateway relays the public list, checks accounts and writes
    # profiles. Account numbers and device keys never reach the browser or disk.
    relays = request("mullvad/relays")
    assert [r["hostname"] for r in relays] == ["se-sto-wg-001", "de-fra-wg-005", "nl-ams-wg-002"]
    assert relays[0] == {"hostname": "se-sto-wg-001", "country_code": "se", "country_name": "Lab",
                         "city_code": "sto", "city_name": "Lab City", "provider": "Lab",
                         "owned": False, "active": False, "daita": True, "speed": 10,
                         "ipv4": "192.0.2.1", "pubkey": base64.b64encode(bytes([1]) * 32).decode()}
    assert request("mullvad/account", {"account": ACCOUNT}) == {
        "expiry": "2999-01-01T00:00:00+00:00", "max_devices": 5, "devices": ["Calm Koala"]}
    assert mullvad.seen[-1][2] == "Bearer lab-access-token"
    request("mullvad/account", {"account": "1234"}, 400)
    request("mullvad/account", {"account": ACCOUNT, "extra": 1}, 400)
    request("mullvad/account", {"account": "0000000000000000"}, 412)
    picks = [dict(id=r["hostname"], city=r["city_name"], country=r["country_code"],
                  pubkey=r["pubkey"], ipv4=r["ipv4"]) for r in relays]

    def mv_import(code=200, **body):
        body = {"revision": request()["policy"]["revision"], "exits": picks[:2], **body}
        return request("mullvad/import", body, code)

    def deleted():
        return sum(1 for m, p, *_ in mullvad.seen if m == "DELETE" and p == "/accounts/v1/devices/dev-1")

    mv_import(400)
    mv_import(400, account=ACCOUNT, **{"from": "tunnel"})
    mv_import(422, **{"from": "tunnel"})
    mv_import(422, **{"from": "absent"})
    mv_import(422, account=ACCOUNT, exits=[])
    mv_import(412, account="0000000000000000")
    assert deleted() == 0 and not any(m == "POST" and p == "/accounts/v1/devices" for m, p, *_ in mullvad.seen)
    # A device registered for exits that are then refused is removed again.
    mv_import(422, account=ACCOUNT, exits=[dict(picks[0], pubkey="bad")])
    mv_import(422, account=ACCOUNT, exits=[dict(picks[0], id="tunnel")])
    mv_import(409, account=ACCOUNT, revision=1)
    assert deleted() == 3
    revision = request()["policy"]["revision"]
    assert mv_import(account=ACCOUNT) == {"ok": True, "device": "Brave Otter"}
    registered = next(json.loads(b) for m, p, _, b in mullvad.seen if m == "POST" and p == "/accounts/v1/devices")
    assert registered["hijack_dns"] is False and len(base64.b64decode(registered["pubkey"])) == 32
    added = {e["worker"]["id"]: e for e in request()["exits"]}
    assert request()["policy"]["revision"] == revision + 1
    assert added["de-fra-wg-005"]["mullvad_device"] == "se-sto-wg-001"
    assert added["de-fra-wg-005"]["worker"]["country"] == "de"
    assert added["tunnel"]["mullvad_device"] is None
    # Reusing an exit's key registers nothing and needs no account.
    posts = len(mullvad.seen)
    assert mv_import(exits=picks[2:], **{"from": "de-fra-wg-005"}) == {"ok": True, "device": None}
    assert len(mullvad.seen) == posts
    mv_import(422, exits=picks[2:], **{"from": "se-sto-wg-001"})
    assert next(e for e in request()["exits"] if e["worker"]["id"] == "nl-ams-wg-002")["mullvad_device"] == "se-sto-wg-001"
    saved = state.read_text()
    assert ACCOUNT not in saved and "lab-access-token" not in saved and "DNS = 10.64.0.1" in saved
    assert "PrivateKey" not in json.dumps(request()) and ACCOUNT not in json.dumps(request())
    for name in ("se-sto-wg-001", "de-fra-wg-005", "nl-ams-wg-002"):
        edit("remove", id=name)
    # A key the account already has: no account, no new device, no call to Mullvad.
    own = base64.b64encode(bytes(range(32))).decode()
    mv_import(400, key=own, address="10.64.0.9/32\nDNS = 1.1.1.1")
    mv_import(400, key="short", address="10.64.0.9/32")
    mv_import(400, key=own)
    mv_import(400, key=own, address="10.64.0.9/32", account=ACCOUNT)
    posts = len(mullvad.seen)
    assert mv_import(key=own, address="10.64.0.9/32, fc00:bbbb:bbbb:bb01::9/128") == {"ok": True, "device": None}
    assert len(mullvad.seen) == posts
    assert own in state.read_text() and "PrivateKey" not in json.dumps(request())
    added = {e["worker"]["id"]: e for e in request()["exits"]}
    assert added[picks[1]["id"]]["mullvad_device"] == picks[0]["id"]
    for pick in picks[:2]:
        edit("remove", id=pick["id"])
    # Mullvad's errors map to fixed statuses and its text is never forwarded.
    bad = lambda status, body=None, head="": reply(status, body, head)
    full = bad(400, {"code": "MAX_DEVICES_REACHED", "detail": "secret detail"})
    for script, path, body, code in [
        ([bad(429, {"code": "THROTTLED"})], "account", {"account": ACCOUNT}, 429),
        ([bad(200, {})], "account", {"account": ACCOUNT}, 502),
        ([bad(200, {"access_token": "t"}), bad(500)], "account", {"account": ACCOUNT}, 502),
        ([bad(200, {"access_token": "t"}), bad(200, {}), bad(200, {})], "account", {"account": ACCOUNT}, 502),
        ([bad(200, {"access_token": "t"}), full], "import", {"account": ACCOUNT}, 507),
        ([bad(200, {"access_token": "t"}), bad(201, {"id": "d", "ipv4_address": "x"})], "import", {"account": ACCOUNT}, 502),
        ([bad(200, {"access_token": "t"}), bad(201, {"id": "a/b", "ipv4_address": "10.64.0.2/32",
                                                      "ipv6_address": "fc00::2/128"})], "import", {"account": ACCOUNT}, 502),
        ([bad(200, {}, "Transfer-Encoding: chunked\r\n")], "relays", None, 502),
        ([b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n[]"], "relays", None, 502),
        ([b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\n"], "relays", None, 502),
        ([b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n"], "relays", None, 502),
        ([b"HTTP/1.1 200 OK\r\nX: " + b"y" * 70000], "relays", None, 502),
        ([b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{x}"], "relays", None, 502),
        ([bad(200, {"not": "a list"})], "relays", None, 502),
        ([b"garbage\r\n\r\n"], "relays", None, 502),
    ]:
        mullvad.script[:] = script
        if path == "import":
            body = {"revision": request()["policy"]["revision"], "exits": picks[:1], **body}
        result = request("mullvad/" + path, body, code)
        assert result is None, result
    # A body sent in pieces is read to its length.
    piece = reply(200, [])
    mullvad.script[:] = [[piece[:-1], piece[-1:]]]
    assert request("mullvad/relays") == []
    print("Mullvad relay list, accounts, device registration and key reuse passed")
    stop(service)
    startup = bootstrap + f'[[exits]]\nid="fixed"\nsocks="{HOST}:{port()}"\n'
    cfg.write_text(startup)
    service = launch(BIN, "serve", str(cfg))
    until(lambda: len(request()["exits"]) == 3)
    assert request()["endpoint"] == address_change["value"]
    request("endpoint", {"previous": address_change["value"], "value": ""})
    assert request()["endpoint"] == before["listen"]
    assert request()["policy"]["disabled"] == ["external"]
    assert request()["exits"][0]["web_socks"] is None
    edit("remove", 422, id="fixed")
    edit("add", 422, exit=dict(remote, id="fixed", socks=f"{HOST}:{port()}"))
    stop(service)
    cfg.write_text(bootstrap + 'web_exits=false\n')
    assert sp.run([BIN, "check", cfg], capture_output=True).returncode == 1
    env = dict(os.environ, WIREPIVOT_WEB_EXITS="true")
    sp.run([BIN, "check", cfg], env=env, check=True)
    env.update(WIREPIVOT_WEB_EXITS="false", WIREPIVOT_EXITS="[]")
    for value in ("[]", "not-json", '[{"id":"invalid"}]'):
        result = sp.run([BIN, "check", cfg], env=dict(env, WIREPIVOT_EXITS=value), capture_output=True)
        assert result.returncode == 1 and value.encode() not in result.stderr
    env["WIREPIVOT_EXITS"] = json.dumps([{"id":"fixed", "socks":f"{HOST}:{port()}"}])
    # An empty Mullvad API address turns the relay browser off.
    cfg.write_text(bootstrap.replace(mullvad_api, 'mullvad_api = ""\n'))
    service = sp.Popen([BIN, "serve", cfg], env=env)
    stack.callback(stop, service)
    until(lambda: not request()["web_exits"])
    assert request()["policy"]["order"] == ["fixed"]
    assert request()["mullvad"] is False
    request("mullvad/relays", code=404)
    request("mullvad/account", {"account": ACCOUNT}, 404)
    edit("remove", 403, id="external")
    stop(service)
    cfg.write_text(bootstrap)
    service = launch(BIN, "serve", str(cfg))
    until(lambda: len(request()["exits"]) == 2)
    for name in ("external", "tunnel"):
        edit("remove", id=name)
    assert request()["exits"] == []
    check_admin("/readyz", 503)
    stop(service)
    print("Web exit bootstrap, validation, mixed sources, persistence and opt-out passed")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as d, contextlib.ExitStack() as stack:
        preflight(Path(d))
        admission(Path(d))
        exercise(Path(d), stack)
