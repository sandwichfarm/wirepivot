import { test } from "node:test";
import assert from "node:assert/strict";
import {
  accountDigits,
  fold,
  defaults,
  filterRelays,
  facets,
  sortRelays,
  selectRange,
  onePerCity,
  picks,
  devices,
  paidUntil,
  ownKey,
  readKey,
} from "../admin/mullvad.js";
import { relays } from "./relays.mjs";

const names = (list) => list.map((r) => r.hostname);
const none = new Set();

test("account numbers are 16 digits, spaces and dashes aside", () => {
  assert.equal(accountDigits("1234 5678 9012 3456"), "1234567890123456");
  assert.equal(accountDigits("1234-5678-9012-3456"), "1234567890123456");
  assert.equal(accountDigits(" 123456789012345"), "");
  assert.equal(accountDigits("1234 5678 9012 345a"), "");
  assert.equal(fold("Malmö"), "malmo");
});

test("filters narrow the relay list", () => {
  const f = (over, added = none, selected = none) =>
    names(filterRelays(relays, { ...defaults(), ...over }, added, selected));
  assert.equal(f({}).length, 9);
  assert.equal(f({ online: false }).length, 10);
  assert.deepEqual(f({ country: "de", city: "Berlin" }), ["de-ber-wg-001"]);
  assert.deepEqual(f({ provider: "xtom", daita: true }), ["de-fra-wg-001"]);
  assert.deepEqual(f({ ownership: "owned", country: "de" }), ["de-fra-wg-005"]);
  assert.equal(f({ ownership: "rented" }).length, 5);
  assert.deepEqual(f({ fast: true, country: "se" }), [
    "se-sto-wg-001",
    "se-sto-wg-002",
    "se-got-wg-101",
  ]);
  assert.deepEqual(f({ query: "  zurich  M247 " }), ["ch-zrh-wg-001"]);
  assert.equal(f({ fast: true }).length, 7);
  assert.deepEqual(f({ query: "malmo", online: false }), ["se-mma-wg-111"]);
  const added = new Set(["se-sto-wg-001"]);
  assert.ok(!f({ hideAdded: true }, added).includes("se-sto-wg-001"));
  assert.deepEqual(f({ selectedOnly: true }, none, added), ["se-sto-wg-001"]);
});

test("facets count relays per country, city and provider", () => {
  const { countries, cities, providers } = facets(relays);
  assert.deepEqual(countries[0], { code: "de", name: "Germany", count: 3 });
  assert.equal(countries.length, 5);
  assert.deepEqual(
    cities.find((c) => c.name === "Stockholm"),
    { name: "Stockholm", cc: "se", count: 2 },
  );
  assert.deepEqual(providers[0], { name: "31173", count: 3 });
});

test("relays sort by any column in either direction", () => {
  assert.equal(sortRelays(relays, "hostname")[0].hostname, "ch-zrh-wg-001");
  assert.equal(sortRelays(relays, "location")[0].hostname, "de-ber-wg-001");
  assert.equal(
    sortRelays(relays, "location", true)[0].hostname,
    "us-nyc-wg-301",
  );
  assert.equal(sortRelays(relays, "provider")[0].hostname, "se-got-wg-101");
  assert.equal(sortRelays(relays, "speed", true)[0].hostname, "se-sto-wg-002");
  assert.equal(sortRelays(relays, "speed").at(0).speed, 0);
});

test("a range takes the target's new state", () => {
  const rows = ["a", "b", "c", "d", "e"];
  assert.deepEqual(
    [...selectRange(new Set(), rows, "b", "d", true)],
    ["b", "c", "d"],
  );
  assert.deepEqual(
    [...selectRange(new Set(rows), rows, "d", "b", false)],
    ["a", "e"],
  );
  // An anchor that is no longer shown selects only the target.
  assert.deepEqual([...selectRange(new Set(), rows, "x", "c", true)], ["c"]);
});

test("one relay per city prefers owned, fast, then low numbers", () => {
  const best = onePerCity(relays.filter((r) => r.active));
  assert.ok(best.includes("se-sto-wg-002"));
  assert.ok(best.includes("de-fra-wg-005"));
  assert.equal(best.length, 7);
  const twins = [relays[0], { ...relays[0], hostname: "se-sto-wg-000" }];
  assert.deepEqual(onePerCity(twins), ["se-sto-wg-000"]);
  assert.deepEqual(onePerCity([twins[0], twins[0]]), ["se-sto-wg-001"]);
});

test("picks carry what the gateway needs for each profile", () => {
  assert.deepEqual(picks(relays, new Set(["de-ber-wg-001"])), [
    {
      id: "de-ber-wg-001",
      city: "Berlin",
      country: "de",
      pubkey: relays[6].pubkey,
      ipv4: relays[6].ipv4,
    },
  ]);
});

test("exits that share a key form one device", () => {
  assert.deepEqual(
    devices([
      { id: "a", mullvad_device: "a" },
      { id: "b", mullvad_device: "a" },
      { id: "c", mullvad_device: "a" },
      { id: "d", mullvad_device: "d" },
      { id: "e", mullvad_device: "d" },
      { id: "f", mullvad_device: "f" },
      { id: "g" },
    ]),
    [
      { id: "a", label: "a and 2 other exits" },
      { id: "d", label: "d and 1 other exit" },
      { id: "f", label: "f" },
    ],
  );
});

test("account expiry reads as a date and days left", () => {
  const now = Date.parse("2027-01-01T00:00:00Z");
  assert.equal(
    paidUntil("2027-01-31T12:00:00+00:00", now),
    "Paid until 31 Jan 2027 (30 days)",
  );
  assert.equal(
    paidUntil("2027-01-02T01:00:00Z", now),
    "Paid until 2 Jan 2027 (1 day)",
  );
  assert.equal(paidUntil("2026-12-01T00:00:00Z", now), "Expired 1 Dec 2026");
  assert.equal(paidUntil(""), "");
  assert.match(paidUntil("2999-01-01T00:00:00Z"), /^Paid until/);
});

test("a key the account already has needs its tunnel address", () => {
  const key = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
  const both = "10.64.0.9/32,fc00:bbbb:bbbb:bb01::9/128";
  assert.ok(ownKey(key, both));
  assert.ok(ownKey(" " + key, " 10.64.0.9/32 "));
  assert.ok(!ownKey(key, "fc00:bbbb:bbbb:bb01::9/128"));
  assert.ok(!ownKey(key, "10.64.0.9"));
  assert.ok(!ownKey(key, both + ","));
  assert.ok(!ownKey(key.slice(1), both));
  assert.ok(!ownKey("", both));
  const file = [
    "# Mullvad se-sto-wg-001",
    "[Interface]",
    "PrivateKey = " + key + " # mine",
    "Address = " + both,
    "DNS = 10.64.0.1",
    "[Peer]",
    "PrivateKey = second",
    "Endpoint = 192.0.2.1:51820",
  ].join("\r\n");
  assert.deepEqual(readKey(file), { key, address: both });
  assert.deepEqual(readKey("nothing here"), { key: "", address: "" });
});
