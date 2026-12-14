// Builds small zip archives for tests: [name, text, method] with method 0
// (stored), 8 (deflate) or any other number for an unsupported method.
export async function zip(files) {
  const enc = new TextEncoder();
  const local = [],
    central = [];
  let offset = 0;
  for (const [name, text, method = 0] of files) {
    const raw = enc.encode(text);
    const body =
      method === 8
        ? new Uint8Array(
            await new Response(
              new Blob([raw])
                .stream()
                .pipeThrough(new CompressionStream("deflate-raw")),
            ).arrayBuffer(),
          )
        : raw;
    const n = enc.encode(name);
    const head = new DataView(new ArrayBuffer(30));
    head.setUint32(0, 0x04034b50, true);
    head.setUint16(8, method, true);
    head.setUint32(18, body.length, true);
    head.setUint32(22, raw.length, true);
    head.setUint16(26, n.length, true);
    local.push(new Uint8Array(head.buffer), n, body);
    const c = new DataView(new ArrayBuffer(46));
    c.setUint32(0, 0x02014b50, true);
    c.setUint16(10, method, true);
    c.setUint32(20, body.length, true);
    c.setUint32(24, raw.length, true);
    c.setUint16(28, n.length, true);
    c.setUint32(42, offset, true);
    central.push(new Uint8Array(c.buffer), n);
    offset += 30 + n.length + body.length;
  }
  const size = central.reduce((a, b) => a + b.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(10, files.length, true);
  end.setUint32(12, size, true);
  end.setUint32(16, offset, true);
  return new Uint8Array(
    await new Blob([
      ...local,
      ...central,
      new Uint8Array(end.buffer),
    ]).arrayBuffer(),
  );
}

// A profile that passes the gateway's checks, with placeholder keys only.
export const profile = ({
  key = "EXAMPLE-PRIVATE-KEY",
  peer = "EXAMPLE-PEER-KEY",
  note = "",
  endpoint = "192.0.2.1:51820",
  extra = "",
} = {}) => `[Interface]
# Key for laptop
PrivateKey = ${key}
Address = 10.64.0.2/32,fc00::2/128
DNS = 10.64.0.1
${extra}
[Peer]
${note}
PublicKey = ${peer}
AllowedIPs = 0.0.0.0/0,::/0
Endpoint = ${endpoint}
`;
