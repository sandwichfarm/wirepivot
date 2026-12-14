"""Can two tunnels share one WireGuard identity (key and peer) at once?

Make-before-break for an exit means starting its successor while the old
tunnel still carries sessions. Starts wireproxy #1, holds an echo stream
through it, starts wireproxy #2 with the same key and peer, sends traffic
through #2, then checks whether #1's stream still works. Then repeats with a
different key for #2. Loopback only, synthetic keys.
"""

import contextlib
import os
import socket
import subprocess as sp
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tests"))
from tunnels import HOST, IP, WP, Origin, TestServer, keypair, port, stop  # noqa: E402


def socks(proxy):
    s = socket.create_connection((HOST, proxy), timeout=3)
    s.sendall(b"\x05\x01\x00")
    assert s.recv(2) == b"\x05\x00"
    s.sendall(b"\x05\x01\x00\x01" + socket.inet_aton(IP) + (8888).to_bytes(2, "big"))
    reply = s.recv(10)
    assert reply[:2] == b"\x05\x00", reply
    return s


def echo(s, n):
    try:
        s.sendall(b"%d\n" % n)
        data = s.recv(100)
        return "ok" if data == b"a%d\n" % n else f"bad reply {data!r}"
    except OSError as e:
        return type(e).__name__


def connect(proxy, deadline=15):
    end = time.monotonic() + deadline
    while True:
        try:
            s = socks(proxy)
            if echo(s, 0) == "ok":
                return s
            s.close()
        except (OSError, AssertionError):
            pass
        assert time.monotonic() < end, "tunnel never came up"
        time.sleep(0.3)


def trial(tmp, stack, same):
    srv = TestServer((HOST, 0), Origin)
    srv.tls, srv.label = None, b"a"
    stack.callback(srv.server_close)
    stack.callback(srv.shutdown)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    keys = [keypair(), keypair()]
    other, peer = keypair()
    udp = port(socket.SOCK_DGRAM)
    peers = "".join(f"[Peer]\nPublicKey = {pub}\nAllowedIPs = 10.88.0.{2 + i}/32\n"
                    for i, (_, pub) in enumerate(keys))
    (tmp / "peer.conf").write_text(f"""[Interface]
Address = {IP}/32
PrivateKey = {other}
ListenPort = {udp}
{peers}[TCPServerTunnel]
ListenPort = 8888
Target = 127.0.0.1:{srv.server_address[1]}
""")
    procs = [sp.Popen([WP, "-s", "-c", str(tmp / "peer.conf")], stderr=sp.DEVNULL)]
    stack.callback(stop, procs[0])
    proxies = []
    for n in range(2):
        priv, _ = keys[0 if same else n]
        address = 2 if same else 2 + n
        proxies.append(port())
        (tmp / f"c{n}.conf").write_text(f"""[Interface]
Address = 10.88.0.{address}/32
PrivateKey = {priv}
[Peer]
PublicKey = {peer}
AllowedIPs = 0.0.0.0/0
Endpoint = 127.0.0.1:{udp}
[Socks5]
BindAddress = {HOST}:{proxies[n]}
""")
    first = sp.Popen([WP, "-s", "-c", str(tmp / "c0.conf")], stderr=sp.DEVNULL)
    stack.callback(stop, first)
    held = connect(proxies[0])
    before = echo(held, 1)
    second = sp.Popen([WP, "-s", "-c", str(tmp / "c1.conf")], stderr=sp.DEVNULL)
    stack.callback(stop, second)
    try:
        fresh = connect(proxies[1])
        through_second = echo(fresh, 2)
    except AssertionError as e:
        through_second = str(e)
    time.sleep(0.5)
    after = echo(held, 3)
    return dict(identity="same key, same peer" if same else "different key, same peer",
                old_stream_before=before, successor=through_second,
                old_stream_after=after)


def main():
    for same in (True, False):
        with tempfile.TemporaryDirectory() as d, contextlib.ExitStack() as stack:
            print(trial(Path(d), stack, same), flush=True)


if __name__ == "__main__":
    os.umask(0o077)
    main()
