"""Does a QUIC connection survive its exit changing under it?

A UDP relay stands in for the gateway. It forwards the client's datagrams to
the server through "exit" socket A, then switches mid-connection to exit
socket B on another local IP (the LAN address when there is one), so the
server sees the same connection arrive from a new address,
as it would after a WireGuard exit change. The client keeps one stream open
and sends numbered messages every 20 ms. The server echoes them.

Loopback only. Needs aioquic (pip install aioquic) and OpenSSL for the
throwaway certificate:

    OPENSSL=/opt/homebrew/opt/openssl@3/bin/openssl python3 spike/quic_rebind.py
"""

import asyncio
import json
import os
import ssl
import sys
import tempfile
import time
from pathlib import Path

from aioquic.asyncio import connect, serve
from aioquic.quic.configuration import QuicConfiguration

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "tests"))
from tunnels import issue  # noqa: E402

HOST = "127.0.0.1"


class Relay(asyncio.DatagramProtocol):
    """Client-facing socket. Datagrams leave through the current exit."""

    def __init__(self, server):
        self.server, self.client, self.exits, self.current = server, None, [], 0
        self.counts = {}

    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, data, addr):
        self.client = addr
        self.exits[self.current].sendto(data, self.server)

    def back(self, data, exit_index):
        self.counts[exit_index] = self.counts.get(exit_index, 0) + 1
        self.transport.sendto(data, self.client)


class Exit(asyncio.DatagramProtocol):
    def __init__(self, relay, index):
        self.relay, self.index = relay, index

    def datagram_received(self, data, addr):
        self.relay.back(data, self.index)


def second_address():
    """This host's LAN address (no packet is sent), else loopback again."""
    import socket

    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))
            return s.getsockname()[0]
        except OSError:
            return HOST


async def echo(reader, writer):
    while data := await reader.read(65536):
        writer.write(data)


async def main(tmp):
    issue(tmp)
    server_cfg = QuicConfiguration(is_client=False, alpn_protocols=["echo"])
    server_cfg.load_cert_chain(tmp / "server.pem", tmp / "leaf.key")
    peers = []

    def handler(reader, writer):
        asyncio.ensure_future(echo(reader, writer))

    def track(*args, **kwargs):
        from aioquic.asyncio.protocol import QuicConnectionProtocol

        proto = QuicConnectionProtocol(*args, **kwargs)
        peers.append(proto)
        return proto

    server = await serve("0.0.0.0", 0, configuration=server_cfg,
                         stream_handler=handler, create_protocol=track)
    server_addr = (HOST, server._transport.get_extra_info("sockname")[1])
    loop = asyncio.get_running_loop()
    relay = Relay(server_addr)
    front, _ = await loop.create_datagram_endpoint(lambda: relay, local_addr=(HOST, 0))
    # Exit B leaves from another local address when the host has one, so the
    # server sees a new IP as well as a new port, as with a real exit change.
    for i, local in enumerate((HOST, second_address())):
        t, _ = await loop.create_datagram_endpoint(lambda i=i: Exit(relay, i),
                                                   local_addr=(local, 0))
        relay.exits.append(t)
    exit_addrs = [t.get_extra_info("sockname")[:2] for t in relay.exits]

    client_cfg = QuicConfiguration(is_client=True, alpn_protocols=["echo"])
    client_cfg.verify_mode = ssl.CERT_NONE
    rtts, sent, received, switched_at = [], 0, 0, None
    peer_seen = []
    async with connect(HOST, front.get_extra_info("sockname")[1],
                       configuration=client_cfg) as client:
        reader, writer = await client.create_stream()
        start = time.monotonic()
        while time.monotonic() - start < 4:
            if switched_at is None and time.monotonic() - start > 1.5:
                relay.current, switched_at = 1, round(time.monotonic() - start, 3)
            sent += 1
            line = b"%d\n" % sent
            began = time.monotonic()
            writer.write(line)
            got = await asyncio.wait_for(reader.readline(), 5)
            assert got == line, (got, line)
            received += 1
            now = time.monotonic()
            rtts.append((began - start, (now - began) * 1000))
            # The address the server believes the connection comes from.
            if peers:
                addr = peers[0]._quic._network_paths[0].addr[:2]
                if not peer_seen or peer_seen[-1][1] != list(addr):
                    peer_seen.append((round(now - start, 3), list(addr)))
            await asyncio.sleep(0.02)
    server.close()
    return dict(
        exits={"A": list(exit_addrs[0]), "B": list(exit_addrs[1])},
        switched_at=switched_at,
        sent=sent, echoed=received,
        median_round_trip_ms=round(sorted(r for _, r in rtts)[len(rtts) // 2], 2),
        # Round trips of the messages sent from the switch until 200 ms after it.
        round_trips_at_switch_ms=[round(r, 2) for t, r in rtts
                                  if switched_at - 0.03 <= t < switched_at + 0.2],
        slowest=[(round(t, 3), round(r, 1)) for t, r in sorted(rtts, key=lambda x: -x[1])[:3]],
        server_view_of_client=peer_seen,
        datagrams_back_per_exit=relay.counts,
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        print(json.dumps(asyncio.run(main(Path(d))), indent=1))
