"""Seamless-switch spike: what does a client see while its exit changes?

Builds the two-peer WireGuard lab from tests/tunnels.py, adds exits a and b,
runs a client workload through the gateway, triggers one transition, and
reports each request's outcome. Only synthetic keys and loopback traffic.

    WIREPROXY=~/go/bin/wireproxy OPENSSL=/opt/homebrew/opt/openssl@3/bin/openssl \
        python3 spike/harness.py [scenario ...]

Set HANDOVER=1 to turn on the experimental make-before-break handover.

A request is one echoed line. Like an HTTP keep-alive client, the workload
checks whether a reused connection was closed while idle before sending on it
(urllib3's is_connection_dropped). Such a close is absorbed: the client opens
a new connection and nobody sees an error. A request whose reply never comes
is a failure the application sees.
"""

import contextlib
import json
import os
import select
import socket
import subprocess as sp
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tests"))
from tunnels import (  # noqa: E402
    BIN, HOST, IP, TOKEN, WP, Origin, TestServer, issue, keypair, port, stop, until,
)
import http.client  # noqa: E402


class Lab:
    def __init__(self, tmp, stack, drain=1, extra="", added="ab"):
        self.tmp, self.stack = tmp, stack
        self.proxy, self.api = port(), port()
        (tmp / "token").write_text(TOKEN)
        ctx, ca = issue(tmp)
        cfg = tmp / "wirepivot.toml"
        cfg.write_text(f'''listen = "{HOST}:{self.proxy}"
wireproxy = "{Path(WP).absolute()}"
drain_seconds = {drain}
clients = ["127.0.0.1/32"]
allow_anonymous = true
allow_private = ["{IP}/32"]
probe_urls = ["https://{IP}:8443/ready"]
probe_ca = "{ca}"
{extra}
[tuning]
interval = 2
timeout = 1
idle = 30
{os.environ.get("TUNING", "")}
{"handover = true" if os.environ.get("HANDOVER") else ""}
[admin]
listen = "{HOST}:{self.api}"
token_file = "{tmp / "token"}"
state_file = "{tmp}/state.json"
web_exits = true
''')
        self.exits = {}
        keys = {name: (keypair(), keypair()) for name in "ab"}
        self.keys = keys
        for name in "ab":
            (priv, pub), (other, peer) = keys[name]
            # Every server also accepts the other exit's key at 10.88.0.3, so a
            # profile can keep its key and move to another server (Mullvad style).
            guest = keys["b" if name == "a" else "a"][0][1]
            udp = port(socket.SOCK_DGRAM)
            tunnels = ""
            for listener, tls in ((8443, ctx), (8888, None)):
                srv = TestServer((HOST, 0), Origin)
                srv.tls, srv.label = tls, name.encode()
                stack.callback(srv.server_close)
                stack.callback(srv.shutdown)
                threading.Thread(target=srv.serve_forever, daemon=True).start()
                tunnels += f"""[TCPServerTunnel]
ListenPort = {listener}
Target = 127.0.0.1:{srv.server_address[1]}
"""
            (tmp / f"{name}-peer.conf").write_text(f"""[Interface]
Address = {IP}/32
PrivateKey = {other}
ListenPort = {udp}
[Peer]
PublicKey = {pub}
AllowedIPs = 10.88.0.2/32
[Peer]
PublicKey = {guest}
AllowedIPs = 10.88.0.3/32
{tunnels}""")
            self.launch(WP, "-s", "-c", str(tmp / f"{name}-peer.conf"))
            self.exits[name] = dict(
                id=name, city="", country="", managed=True,
                socks=f"{HOST}:{port()}",
                secret=f"""[Interface]
Address = 10.88.0.2/32
PrivateKey = {priv}
DNS = {IP}
[Peer]
PublicKey = {peer}
AllowedIPs = 0.0.0.0/0
Endpoint = 127.0.0.1:{udp}
""")
        self.service = self.launch(BIN, "serve", str(cfg))
        until(lambda: self.request() is not None)
        for name in added:
            self.edit("add", exit=self.exits[name])
        self.added = added
        self.ready()

    def launch(self, *args):
        log = open(self.tmp / "gateway.log", "ab") if args[0] != WP else sp.DEVNULL
        proc = sp.Popen(args, stderr=log)
        self.stack.callback(stop, proc)
        return proc

    def request(self, path="status", data=None):
        c = http.client.HTTPConnection(HOST, self.api, timeout=3)
        c.request("POST" if data else "GET", "/api/" + path,
                  json.dumps(data) if data else None,
                  {"Authorization": "Bearer " + TOKEN,
                   "Content-Type": "application/json"})
        r = c.getresponse()
        body = r.read()
        c.close()
        assert r.status == 200, (r.status, body)
        return json.loads(body) if body else None

    def edit(self, action, **change):
        revision = self.request()["policy"]["revision"]
        return self.request("exits", {"revision": revision,
                                      "change": {"action": action, **change}})

    def policy(self, **fields):
        self.request("policy", dict(self.request()["policy"], **fields))

    def ready(self, n=None):
        n = n or len(self.added)
        until(lambda: sum(e["state"] in ("Ready", "Degraded")
                          for e in self.request()["exits"]) == n, 30)


def open_session(lab):
    s = socket.create_connection((HOST, lab.proxy), timeout=5)
    s.sendall(b"\x05\x01\x00")
    assert s.recv(2) == b"\x05\x00"
    s.sendall(b"\x05\x01\x00\x01" + socket.inet_aton(IP) + (8888).to_bytes(2, "big"))
    reply = b""
    while len(reply) < 10:
        chunk = s.recv(10 - len(reply))
        assert chunk, "gateway closed during handshake"
        reply += chunk
    assert reply[:2] == b"\x05\x00", reply
    return s


def dropped(s):
    """True when the peer closed this idle connection (EOF or RST pending)."""
    readable, _, _ = select.select([s], [], [], 0)
    if not readable:
        return False
    try:
        return s.recv(1, socket.MSG_PEEK) == b""
    except OSError:
        return True


def readline(s, deadline):
    data = b""
    while not data.endswith(b"\n"):
        s.settimeout(max(0.01, deadline - time.monotonic()))
        chunk = s.recv(4096)
        if not chunk:
            raise EOFError
        data += chunk
    return data


class Workload:
    """Sends numbered lines with a think time `gap` and records every outcome."""

    def __init__(self, lab, gap, seconds):
        self.lab, self.gap, self.seconds = lab, gap, seconds
        self.ok = self.absorbed = 0
        self.failed = []          # (t, kind) a request the application saw fail
        self.exits = []           # (t, label) each time the serving exit changed
        self.start = time.monotonic()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def t(self):
        return round(time.monotonic() - self.start, 2)

    def run(self):
        s, n, label = None, 0, None
        while time.monotonic() - self.start < self.seconds:
            if s is not None and dropped(s):
                self.absorbed += 1
                s.close()
                s = None
            if s is None:
                try:
                    s = open_session(self.lab)
                except Exception as e:  # noqa: BLE001
                    self.failed.append((self.t(), "connect " + type(e).__name__))
                    time.sleep(0.2)
                    continue
            n += 1
            try:
                s.sendall(b"%d\n" % n)
                answer = readline(s, time.monotonic() + 5)
                assert answer[1:] == b"%d\n" % n, answer
                if answer[:1] != label:
                    label = answer[:1]
                    self.exits.append((self.t(), label.decode()))
                self.ok += 1
            except (OSError, EOFError) as e:
                kind = "reset" if isinstance(e, ConnectionResetError) else (
                    "eof" if isinstance(e, EOFError) else type(e).__name__)
                self.failed.append((self.t(), kind))
                s.close()
                s = None
                continue
            time.sleep(self.gap)
        if s:
            s.close()

    def report(self):
        self.thread.join()
        return dict(ok=self.ok, absorbed_idle_closes=self.absorbed,
                    failed=self.failed, exits=self.exits)


def probe(lab):
    """Where a new session goes, and each exit's state, right now."""
    try:
        s = open_session(lab)
        s.sendall(b"x\n")
        label = readline(s, time.monotonic() + 5)[:1].decode()
        s.close()
    except Exception as e:  # noqa: BLE001
        label = "failed: " + type(e).__name__
    states = {e["worker"]["id"]: e["state"] for e in lab.request()["exits"]}
    return dict(new_session=label, states=states)


class Prober:
    """Opens a fresh session every 0.2 s and records where it went."""

    def __init__(self, lab, seconds):
        self.lab, self.seconds, self.seen = lab, seconds, []
        self.start = time.monotonic()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        while time.monotonic() - self.start < self.seconds:
            label = probe(self.lab)["new_session"]
            t = round(time.monotonic() - self.start, 1)
            if not self.seen or self.seen[-1][1] != label:
                self.seen.append((t, label))
            time.sleep(0.2)

    def report(self):
        self.thread.join()
        return self.seen


def serving(lab, w):
    until(lambda: w.exits, 10)
    return w.exits[-1][1]


# A stream is always mid-request (a websocket or a download); keepalive has
# think time between requests, like an HTTP/1.1 client.
WORKLOADS = (("stream", 0), ("keepalive", 0.5))


# Each scenario returns a dict of workload reports.
def lifetime(lab):
    """random policy with schedule: every session ends after 2 s."""
    out = {}
    for name, gap in WORKLOADS:
        out[name] = Workload(lab, gap, 7).report()
    return out


def profile_edit(lab):
    """The serving exit's profile changes: its worker retires and drains."""
    out = {}
    for name, gap in WORKLOADS:
        w = Workload(lab, gap, 6)
        current = serving(lab, w)
        time.sleep(1)
        e = lab.exits[current]
        e["secret"] += "# rotated\n"
        lab.edit("edit", exit=e)
        time.sleep(1.5)
        after = probe(lab)
        out[name] = dict(w.report(), after_edit=after)
        lab.ready()
    return out


def disable(lab):
    """The serving exit is disabled in the policy, as an operator rotation."""
    out = {}
    for name, gap in WORKLOADS:
        w = Workload(lab, gap, 6)
        current = serving(lab, w)
        time.sleep(1)
        lab.policy(disabled=[current])
        out[name] = w.report()
        lab.policy(disabled=[])
        lab.ready()
    return out


def probe(lab):
    """Where a new session goes, and each exit's state, right now."""
    try:
        s = open_session(lab)
        s.sendall(b"x\n")
        label = readline(s, time.monotonic() + 5)[:1].decode()
        s.close()
    except Exception as e:  # noqa: BLE001
        label = "failed: " + type(e).__name__
    states = {e["worker"]["id"]: e["state"] for e in lab.request()["exits"]}
    return dict(new_session=label, states=states)


class Prober:
    """Opens a fresh session every 0.2 s and records where it went."""

    def __init__(self, lab, seconds):
        self.lab, self.seconds, self.seen = lab, seconds, []
        self.start = time.monotonic()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        while time.monotonic() - self.start < self.seconds:
            label = probe(self.lab)["new_session"]
            t = round(time.monotonic() - self.start, 1)
            if not self.seen or self.seen[-1][1] != label:
                self.seen.append((t, label))
            time.sleep(0.2)

    def report(self):
        self.thread.join()
        return self.seen


def serving(lab, w):
    until(lambda: w.exits, 10)
    return w.exits[-1][1]


# A stream is always mid-request (a websocket or a download); keepalive has
# think time between requests, like an HTTP/1.1 client.
WORKLOADS = (("stream", 0), ("keepalive", 0.5))


# Each scenario returns a dict of workload reports.
def lifetime(lab):
    """random policy with schedule: every session ends after 2 s."""
    out = {}
    for name, gap in WORKLOADS:
        out[name] = Workload(lab, gap, 7).report()
    return out


def profile_edit(lab):
    """The serving exit's profile changes: its worker retires and drains."""
    out = {}
    for name, gap in WORKLOADS:
        w = Workload(lab, gap, 6)
        current = serving(lab, w)
        time.sleep(1)
        e = lab.exits[current]
        e["secret"] += "# rotated\n"
        lab.edit("edit", exit=e)
        time.sleep(1.5)
        after = probe(lab)
        out[name] = dict(w.report(), after_edit=after)
        lab.ready()
    return out


def disable(lab):
    """The serving exit is disabled in the policy, as an operator rotation."""
    out = {}
    for name, gap in WORKLOADS:
        w = Workload(lab, gap, 6)
        current = serving(lab, w)
        time.sleep(1)
        lab.policy(disabled=[current])
        out[name] = w.report()
        lab.policy(disabled=[])
        lab.ready()
    return out


def cold(lab):
    """warm = 1: the cold exit moves first in priority, so it starts and the
    serving exit goes cold after the drain window."""
    out = {}
    for name, gap in WORKLOADS:
        w = Workload(lab, gap, 8)
        current = serving(lab, w)
        time.sleep(1)
        other = "b" if current == "a" else "a"
        lab.policy(order=[other, current])
        out[name] = w.report()
    return out


def swap(lab, secret=None):
    """One-exit pool. Exit a's profile moves to another server (b's profile:
    another key too) while a stream is open. Does the stream survive, and can
    new sessions start right away? A session opened while the old tunnel
    stands in is held past the switch, then the exit's session count is read:
    it must return to 0: sessions from before the edit do not count."""
    w = Workload(lab, 0, 6)
    serving(lab, w)
    p = Prober(lab, 6)
    time.sleep(1)
    lab.edit("edit", exit=dict(lab.exits["a"], secret=secret or lab.exits["b"]["secret"]))
    time.sleep(0.3)
    try:
        held = open_session(lab)
        held.sendall(b"held\n")
        held_on = readline(held, time.monotonic() + 5)[:1].decode()
    except Exception as e:  # noqa: BLE001
        held, held_on = None, "failed: " + type(e).__name__
    seen = p.report()
    if held:
        held.close()
    time.sleep(0.5)
    count = lab.request()["exits"][0]["worker"]["count"]
    return dict(stream=w.report(), new_sessions=seen, held_session_exit=held_on,
                count_after_close=count, expected_count=0)


def swap_same_key(lab):
    """As swap, but the profile keeps its private key and only the server
    changes, as when a Mullvad or Surfshark profile moves to another server."""
    a, b = lab.exits["a"]["secret"], lab.exits["b"]["secret"]
    field = lambda text, key: text.split(key + " = ")[1].split("\n")[0]  # noqa: E731
    moved = (a.replace(field(a, "PublicKey"), field(b, "PublicKey"))
              .replace(field(a, "Endpoint"), field(b, "Endpoint"))
              .replace("Address = 10.88.0.2/32", "Address = 10.88.0.3/32"))
    return swap(lab, moved)


SCENARIOS = {
    "swap": (swap, dict(added="a"), ""),
    "swap-same-key": (swap_same_key, dict(added="a"), ""),
    "lifetime": (lifetime, dict(extra='policy = "random"'),
                 "schedule = true\nmin = 2\nmax = 2"),
    "profile-edit": (profile_edit, {}, ""),
    "disable": (disable, {}, ""),
}


def main():
    names = sys.argv[1:] or list(SCENARIOS)
    drain = int(os.environ.get("DRAIN", "1"))
    results = {}
    for name in names:
        fn, kwargs, tuning = SCENARIOS[name]
        os.environ["TUNING"] = tuning
        with tempfile.TemporaryDirectory() as d, contextlib.ExitStack() as stack:
            lab = Lab(Path(d), stack, drain=drain, **kwargs)
            try:
                results[name] = fn(lab)
            finally:
                if os.environ.get("LOG"):
                    Path(os.environ["LOG"]).write_text((Path(d) / "gateway.log").read_text())
        print(name, json.dumps(results[name]), flush=True)
    out = os.environ.get("OUT")
    if out:
        Path(out).write_text(json.dumps(results, indent=1))


if __name__ == "__main__":
    os.umask(0o077)
    main()
