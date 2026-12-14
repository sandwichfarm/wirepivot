import { test } from "node:test";
import assert from "node:assert/strict";
import {
  readProfile,
  guess,
  unique,
  unzip,
  countryName,
  countries,
  cities,
} from "../admin/wg.js";

import { zip, profile as make } from "./zip.mjs";

const profile = ({ peerNote = "", endpoint, extra } = {}) =>
  make({ note: peerNote, endpoint, extra });

test("profiles follow the gateway's rules", () => {
  const ok = readProfile(profile());
  assert.equal(ok.error, "");
  assert.equal(ok.identity, "EXAMPLE-PRIVATE-KEY\0EXAMPLE-PEER-KEY");
  assert.equal(ok.endpoint, "192.0.2.1:51820");
  for (const [text, error] of [
    ["hello", "Not a WireGuard profile"],
    [profile({ extra: "PostUp = iptables" }), "Unsupported setting PostUp"],
    [
      profile().replace("[Peer]", "[Wiregaurd]"),
      "Unsupported section [Wiregaurd]",
    ],
    [
      profile().replace("DNS = 10.64.0.1", "DNS = dns.example"),
      "Needs a numeric DNS server",
    ],
    [
      profile().replace("DNS = 10.64.0.1", "DNS = $DNS"),
      "Missing value for DNS",
    ],
    [
      profile().replace("0.0.0.0/0,::/0", "10.0.0.0/8"),
      "AllowedIPs needs a default route",
    ],
    [profile().replace(/PrivateKey.*\n/, ""), "No private key"],
    [profile() + "[Peer]\nPublicKey = b\n", "Needs exactly one peer"],
    [profile({ extra: "PrivateKey = again" }), "More than one private key"],
  ])
    assert.equal(readProfile(text).error, error);
  assert.equal(
    readProfile(profile().replace("10.64.0.1", "fd00::1")).error,
    "",
  );
  // Windscribe's "PreSharedKey" is sent in WireGuard's own spelling.
  const windscribe = readProfile(
    profile().replace("[Peer]", "[Peer]\nPreSharedKey = psk"),
  );
  assert.equal(windscribe.error, "");
  assert.match(windscribe.text, /^PresharedKey = psk$/m);
  // Errors never quote profile contents.
  assert.ok(
    !readProfile(profile({ extra: "Secret = KEYMATERIAL" })).error.includes(
      "KEYMATERIAL",
    ),
  );
});

// File name, peer comment, endpoint → ID, country, city, where the country came from.
// prettier-ignore
const cases = [
  ["mullvad-se-sto-wg-001.conf", "", "", "se-sto-001", "se", "Stockholm", "name"],
  ["se-mma-wg-002.conf", "", "185.213.154.68:51820", "se-mma-002", "se", "Malmö", "name"],
  ["mullvad-us-nyc-wg-301.conf", "", "", "us-nyc-301", "us", "New York", "name"],
  ["mlvd-ch3.conf", "", "", "ch-3", "ch", "", "name"],
  ["mullvad-se4.conf", "", "", "se-4", "se", "", "name"],
  ["wg-NL-FREE-12.conf", "# NL-FREE#12", "", "nl-12", "nl", "", "file"],
  ["ProtonVPN-CH-NL-1.conf", "# CH-NL#1", "", "nl-1", "nl", "", "file"],
  ["proton.conf", "# US-CA#45", "", "us-45", "us", "", "file"],
  ["proton.conf", "# NO#21", "", "no-21", "no", "", "file"],
  ["proton-uk.conf", "# UK#3", "", "gb-3", "gb", "", "file"],
  ["swiss1-CH-5.conf", "", "", "ch-5", "ch", "", "name"],
  ["nl-ams.prod.surfshark.com_wg.conf", "", "", "nl-ams", "nl", "Amsterdam", "name"],
  ["surfshark.conf", "", "de-fra.prod.surfshark.com:51820", "de-fra", "de", "Frankfurt", "file"],
  ["se-sto.conf", "", "se-sto.prod.surfshark.com:51820", "se-sto", "se", "Stockholm", "name"],
  ["us-dtw.conf", "", "", "us-dtw", "us", "Detroit", "name"],
  ["ch-zur.conf", "", "", "ch-zur", "ch", "Zurich", "name"],
  ["uk-lon.conf", "", "", "gb-lon", "gb", "London", "name"],
  ["nordlynx.conf", "", "nl123.nordvpn.com:51820", "nl-123", "nl", "", "file"],
  ["NordVPN Japan #673.conf", "", "", "jp-673", "jp", "", "name"],
  ["United States/New York/us9591.conf", "", "us9591.nordvpn.com:51820", "us-nyc-9591", "us", "New York", "name"],
  ["AirVPN_Netherlands_UDP-1637.conf", "", "", "nl", "nl", "", "name"],
  ["AirVPN_NL-Amsterdam_Alchiba_UDP-1637.conf", "", "", "nl-ams", "nl", "Amsterdam", "name"],
  ["AirVPN_BE-Brussels_Columba_UDP-1637.conf", "", "", "be-bru", "be", "Brussels", "name"],
  ["AirVPN_US-SanJose-California_Imai_UDP-1637-Entry3.conf", "", "", "us-sjc", "us", "San Jose", "name"],
  ["AirVPN_United-States_UDP-1637-Entry3.conf", "", "europe3.vpn.airdns.org:1637", "us", "us", "", "name"],
  ["airvpn.conf", "", "nl3.vpn.airdns.org:1637", "nl-3", "nl", "", "file"],
  ["Windscribe-Amsterdam-Tulip.conf", "", "", "nl-ams", "nl", "Amsterdam", "name"],
  ["Lima-Amaru.conf", "", "", "pe-lim", "pe", "Lima", "name"],
  ["1.conf", "", "lim-367-wg.whiskergalaxy.com:443", "pe-lim-367", "pe", "Lima", "file"],
  ["PIA-Iceland-1605054556.conf", "", "", "is", "is", "", "name"],
  ["ovpn.conf", "", "vpn31.prd.losangeles.ovpn.com:9929", "us-lax-31", "us", "Los Angeles", "file"],
  ["ivpn.conf", "", "nl1.wg.ivpn.net:2049", "nl-1", "nl", "", "file"],
  ["ivpn.conf", "", "us-tx1.wg.ivpn.net:2049", "us-1", "us", "", "file"],
  ["ivpn-gb.conf", "", "gb-man1.wg.ivpn.net:2049", "gb-man-1", "gb", "Manchester", "file"],
  ["azirevpn-es-mad.conf", "", "es-mad.azirevpn.net:51820", "es-mad", "es", "Madrid", "name"],
  ["UnitedStates-LosAngeles.conf", "", "", "us-lax", "us", "Los Angeles", "name"],
  ["São Paulo.conf", "", "", "br-sao", "br", "São Paulo", "name"],
  ["San José.conf", "", "", "cr-sjn", "cr", "San José", "name"],
  ["costa-rica.conf", "", "", "cr", "cr", "", "name"],
  ["my-home-tunnel.conf", "", "203.0.113.9:51820", "my-home-tunnel", "", "", undefined],
  ["it-works.conf", "", "", "it-works", "", "", undefined],
];
for (const [file, note, endpoint, id, country, city, from] of cases)
  test("guesses " + file, () => {
    const g = guess(
      file,
      readProfile(profile({ peerNote: note, endpoint: endpoint || undefined })),
    );
    assert.deepEqual(
      [g.id, g.country, g.city, g.from.country],
      [id, country, city, from],
    );
  });

test("IDs stay unique and valid", () => {
  assert.equal(unique("nl-1", new Set()), "nl-1");
  assert.equal(unique("nl-1", new Set(["nl-1", "nl-1-2"])), "nl-1-3");
  const long = "x".repeat(48);
  assert.equal(unique(long, new Set([long])).length, 48);
  const g = guess("Ünïcode & spaces (copy).conf", readProfile(profile()));
  assert.match(g.id, /^[a-z0-9_-]{1,48}$/);
  assert.equal(guess("....conf", readProfile(profile())).id, "exit");
});

test("country and city lists", () => {
  assert.equal(countryName("nl"), "Netherlands");
  assert.equal(countryName("zz"), "");
  assert.ok(countries.length > 240);
  assert.ok(cities.some((c) => c.name === "Stockholm" && c.cc === "se"));
  assert.equal(new Set(cities.map((c) => c.cc + c.name)).size, cities.length);
});

test("zip bundles", async () => {
  const files = await unzip(
    await zip([
      ["mullvad_config_linux/", ""],
      ["mullvad_config_linux/se-sto-wg-001.conf", profile(), 8],
      ["readme.txt", "hello"],
      ["odd.conf", "x", 12],
    ]).then((b) => b.buffer),
  );
  assert.deepEqual(
    files.map((f) => f.name),
    ["mullvad_config_linux/se-sto-wg-001.conf", "readme.txt", "odd.conf"],
  );
  assert.equal(files[2].data, null);
  assert.equal(new TextDecoder().decode(files[0].data), profile());
  await assert.rejects(unzip(new ArrayBuffer(40)), /Not a zip/);
  const damaged = await zip([["a.conf", "x"]]);
  damaged[damaged.length - 22 - 46 - 6] ^= 0xff;
  await assert.rejects(unzip(damaged.buffer), /Damaged zip/);
});
