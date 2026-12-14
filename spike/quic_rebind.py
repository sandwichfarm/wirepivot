"""Does a QUIC connection survive its exit changing under it?

A UDP relay stands in for the gateway. It forwards the client's datagrams to
the server through "exit" socket A, then switches mid-connection to exit
socket B, so the server sees the same connection arrive from a new address,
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

    server = await serve(HOST, 0, configuration=server_cfg,
                         stream_handler=handler, create_protocol=track)
    server_addr = server._transport.get_extra_info("sockname")[:2]
    loop = asyncio.get_running_loop()
    relay = Relay(server_addr)
    front, _ = await loop.create_datagram_endpoint(lambda: relay, local_addr=(HOST, 0))
    for i in range(2):
        t, _ = await loop.create_datagram_endpoint(lambda i=i: Exit(relay, i),
                                                   local_addr=(HOST, 0))
        relay.exits.append(t)
    exit_addrs = [t.get_extra_info("sockname")[:2] for t in relay.exits]

    client_cfg = QuicConfiguration(is_client=True, alpn_protocols=["echo"])
    client_cfg.verify_mode = ssl.CERT_NONE
    gaps, sent, received, switched_at = [], 0, 0, None
    peer_seen = []
    async with connect(HOST, front.get_extra_info("sockname")[1],
                       configuration=client_cfg) as client:
        reader, writer = await client.create_stream()
        start = time.monotonic()
        last = start
        while time.monotonic() - start < 4:
            if switched_at is None and time.monotonic() - start > 1.5:
                relay.current, switched_at = 1, round(time.monotonic() - start, 3)
            sent += 1
            line = b"%d\n" % sent
            writer.write(line)
            got = await asyncio.wait_for(reader.readline(), 5)
            assert got == line, (got, line)
            received += 1
            now = time.monotonic()
            gaps.append(now - last)
            last = now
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
        worst_round_trip_ms=round(max(gaps) * 1000 - 20, 1),
        server_view_of_client=peer_seen,
        datagrams_back_per_exit=relay.counts,
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        print(json.dumps(asyncio.run(main(Path(d))), indent=1))
