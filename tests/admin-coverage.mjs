import { build } from "vite";
import { createInstrumenter } from "istanbul-lib-instrument";
import coverage from "istanbul-lib-coverage";
import { chromium } from "playwright";
import { resolve } from "node:path";
import assert from "node:assert/strict";
import { data } from "./fixture.mjs";
import { zip, profile } from "./zip.mjs";
import { relays } from "./relays.mjs";

data.mullvad = true;
// Probe bins ignore stale results and preserve failures in a mixed minute.
data.exits[1].worker.history.push(
  [data.now - 7200, true],
  [data.now - 2400, true],
);
const outDir = resolve("target/ui-coverage");
const instrument = createInstrumenter({
  esModules: true,
  coverageGlobalScope: "window",
  coverageGlobalScopeFunc: false,
});
await build({
  root: "admin",
  build: { outDir, emptyOutDir: true },
  logLevel: "error",
  plugins: [
    {
      name: "coverage",
      enforce: "pre",
      transform(code, id) {
        if (id === resolve("admin/main.js"))
          return instrument.instrumentSync(code, "main.js");
        if (
          ["Console.vue", "Suggest.vue", "Mullvad.vue"].some(
            (f) => id === resolve("admin", f),
          )
        )
          return code.replace(
            /<script( setup)?>([\s\S]*?)<\/script>/,
            (_, setup = "", script) =>
              "<script" +
              setup +
              ">" +
              instrument.instrumentSync(script, id.split("/").pop()) +
              "</script>",
          );
      },
    },
  ],
});

const browser = await chromium.launch(
  process.env.CI ? {} : { channel: "chrome" },
);
const page = await browser.newPage({ viewport: { width: 1360, height: 940 } });
page.setDefaultTimeout(4000);
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// Vue reports render errors to the console instead of throwing.
page.on("console", (m) => {
  if (m.type() === "error" && !m.text().startsWith("Failed to load resource"))
    errors.push(m.text());
});
const button = (name) => page.getByRole("button", { name, exact: true });
const click = (name) => button(name).click();
const visible = (text) => page.getByText(text).first().waitFor();
// Inner tabs of the selected pool, picked by their label.
const tab = (name) =>
  page.locator(".pool-tabs button", { hasText: name }).click();
const fill = (i, value) => page.locator("input").nth(i).fill(String(value));
// Drops files built in the page, as a file manager would.
const dropFiles = (files, type = "drop") =>
  page.evaluate(
    ([files, type]) => {
      const dt = new DataTransfer();
      for (const [name, text] of files) dt.items.add(new File([text], name));
      document.querySelector("main.wrap").dispatchEvent(
        new DragEvent(type, {
          dataTransfer: dt,
          bubbles: true,
          cancelable: true,
        }),
      );
    },
    [files, type],
  );
const choose = async (button, files) => {
  const chooser = page.waitForEvent("filechooser");
  await click(button);
  await (await chooser).setFiles(files);
};
const conf = (name, options) => ({
  name,
  mimeType: "text/plain",
  buffer: Buffer.from(profile(options)),
});
let nextError, delay, response;
let lastRoute,
  routeResult = null;
// Enough relays to overflow the pool.
const mullvadRelays = [
  ...relays,
  ...Array.from({ length: 125 }, (_, i) => ({
    ...relays[9],
    hostname: "us-nyc-wg-" + (400 + i),
  })),
];
let account, lastMullvad, mvError;
let lastChange, lastExit;
await page.route("**/*", async (route) => {
  const request = route.request();
  const path = new URL(request.url()).pathname;
  if (!path.startsWith("/api/")) {
    if (!["/", "/app.js", "/app.css", "/app.svg"].includes(path))
      return route.abort();
    return route.fulfill({
      path: outDir + (path === "/" ? "/index.html" : path),
    });
  }
  if (delay && path === "/api/status") {
    response = route;
    return;
  }
  if (nextError) {
    const status = nextError;
    nextError = null;
    return route.fulfill({ status });
  }
  if (path === "/api/route") {
    lastRoute = request.postDataJSON();
    return route.fulfill({ json: { rule: routeResult } });
  }
  // Status polls must not take an error meant for a Mullvad call.
  if (mvError && path.startsWith("/api/mullvad/")) {
    const status = mvError;
    mvError = null;
    return route.fulfill({ status });
  }
  if (path === "/api/mullvad/relays")
    return route.fulfill({ json: mullvadRelays });
  if (path === "/api/mullvad/account") {
    lastMullvad = request.postDataJSON();
    return route.fulfill({ json: account });
  }
  if (path === "/api/mullvad/import") {
    const body = (lastMullvad = request.postDataJSON());
    assert.equal(body.revision, data.policy.revision);
    for (const x of body.exits)
      data.exits.push({
        worker: { ...x, managed: true, count: 0, ms: 0, history: [] },
        state: "Warming",
        health: "Warming",
        web_socks: "127.0.0.1:" + (12000 + data.exits.length),
        mullvad_device: body.from || body.exits[0].id,
      });
    data.policy.order = data.exits.map((e) => e.worker.id);
    data.policy.revision++;
    return route.fulfill({
      json: { ok: true, device: body.account ? "Calm Koala" : null },
    });
  }
  if (path === "/api/change") {
    lastChange = request.postDataJSON();
    if (lastChange.action !== "probe")
      data.exits.find((e) => e.worker.id === lastChange.id).state =
        lastChange.action === "resume" ? "Ready" : "Draining";
  }
  if (path === "/api/exits") {
    const { revision, change } = (lastExit = request.postDataJSON());
    assert.equal(revision, data.policy.revision);
    if (change.action === "remove")
      data.exits = data.exits.filter((e) => e.worker.id !== change.id);
    else {
      const { id, city, country, socks, managed } =
        change.exit || change.exits[0];
      const item = {
        worker: { id, city, country, managed, count: 0, ms: 0, history: [] },
        state: "Warming",
        health: "Warming",
        web_socks: socks,
        isolate: change.exit?.isolate,
        has_credentials:
          !change.clear_credentials &&
          Boolean(
            change.exit?.secret ||
            data.exits.find((e) => e.worker.id === id)?.has_credentials,
          ),
      };
      if (change.action === "add") data.exits.push(item);
      else if (change.action === "import")
        for (const x of change.exits)
          data.exits.push({
            ...item,
            worker: {
              ...item.worker,
              id: x.id,
              city: x.city,
              country: x.country,
            },
            web_socks: x.socks || "127.0.0.1:" + (12000 + data.exits.length),
          });
      else data.exits[data.exits.findIndex((e) => e.worker.id === id)] = item;
    }
    data.policy.order = data.exits.map((e) => e.worker.id);
    data.policy.revision++;
  }
  if (path === "/api/endpoint") {
    const { previous, value } = request.postDataJSON();
    assert.equal(previous, data.client_endpoint);
    data.client_endpoint = value;
    data.endpoint = value || data.automatic_endpoint;
  }
  if (path === "/api/clients") {
    const { address, name } = request.postDataJSON();
    data.clients.find((c) => c.address === address).name = name;
  }
  if (path === "/api/policy") {
    data.policy = request.postDataJSON();
    data.policy.revision++;
    data.hits = [...data.policy.rules.map((_, i) => 10 * (i + 1)), 48117];
  }
  return route.fulfill({ json: data });
});
try {
  await page.clock.install();
  await page.goto("http://127.0.0.1/");
  await fill(0, "test-token");
  for (const [status, text] of [
    [401, "Invalid token"],
    [500, "Request failed"],
  ]) {
    nextError = status;
    await click("Sign in");
    await visible(text);
  }
  await click("Sign in");
  await visible("Gateway overview");
  await page.locator(".trace").hover();
  await click("24h");
  await page.evaluate(() =>
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: async (text) => {
          window.copied = text;
        },
      },
    }),
  );
  await click("Copy endpoint");
  assert.equal(await page.evaluate(() => window.copied), data.endpoint);
  await page.clock.fastForward(1700);
  await click("Edit client endpoint");
  await visible("Listen address");
  await visible("192.0.2.10");
  await page.getByText("How do I connect from another device?").click();
  await visible("For containers on the same network");
  const address = page.getByLabel("Client address");
  await address.fill("invalid");
  nextError = 422;
  await click("Save endpoint");
  await visible("Enter a hostname or IP and port, such as");
  await address.fill("proxy.example.org:3128");
  nextError = 409;
  await click("Save endpoint");
  await visible("client endpoint changed elsewhere");
  await click("Cancel");
  await click("Edit client endpoint");
  assert.equal(await address.inputValue(), "");
  await address.fill("proxy.example.org:3128");
  await click("Save endpoint");
  await visible("Client endpoint updated");
  await click("Copy endpoint");
  assert.equal(
    await page.evaluate(() => window.copied),
    "proxy.example.org:3128",
  );
  await click("Edit client endpoint");
  await click("Use automatic");
  await click("Save endpoint");
  await visible("Client endpoint updated");
  assert.equal(data.endpoint, data.listen);
  await page.evaluate(() => {
    navigator.clipboard.writeText = () => {
      throw Error("denied");
    };
  });
  await click("Copy endpoint");
  await visible("Proxy address");
  const original = { ...data };
  Object.assign(data, {
    listen: "0.0.0.0:1080",
    loopback: false,
    local_ips: ["192.0.2.10", "198.51.100.10"],
    automatic_endpoint: null,
    endpoint: null,
  });
  await page.clock.fastForward(5100);
  await visible("Set address");
  assert.equal(
    await page.getByRole("button", { name: "Copy endpoint" }).count(),
    0,
  );
  await click("Edit client endpoint");
  await visible("No single local address");
  await click("Cancel");
  Object.assign(data, original);
  for (const exit of data.exits) exit.health = exit.state = "Down";
  await page.clock.fastForward(5100);
  await visible("No healthy exits");
  data.exits[0].state = data.exits[0].health = "Recovering";
  for (const exit of data.exits.slice(1)) exit.state = exit.health = "Ready";
  await click("Check all exits");
  await visible("1 of 4 warm exits need attention");
  assert.equal(lastChange.id, null);
  await click("Inspect");
  await visible("recovery checks");
  nextError = 429;
  await click("Check now");
  await visible("Too many attempts");
  await click("Check now");
  await visible("Probe requested");
  assert.equal(lastChange.id, "ams-01");
  await page.locator(".side").nth(1).click();
  nextError = 409;
  await click("Drain exit");
  await visible("Revision conflict");
  await click("Drain exit");
  await visible("Draining fra-02");
  await visible("Open streams close when the drain window ends");
  // Its last stream closes on the next refresh, and it stays out of rotation.
  data.exits.find((e) => e.worker.id === "fra-02").state = "Drained";
  await page.clock.fastForward(5100);
  await visible("No worker runs and no streams are open");
  await click("Resume");
  await visible("fra-02 resumed");
  await click("Overview");
  await page.locator(".policyLink").click();
  await tab("Exits");
  const enable = (id) =>
    page.getByRole("switch", { name: "Enable " + id }).click();
  for (const id of ["fra-02", "hel-03", "lon-04"]) await enable(id);
  await visible("Keep at least one ready");
  await enable("ams-01");
  await visible("Enable at least one");
  await click("Discard");
  await tab("Rotation");
  const policy = (i) => page.locator(".choices > button").nth(i).click();
  const range = async (min, max) => {
    await page.getByLabel("Shortest", { exact: true }).fill(min);
    await page.getByLabel("Longest", { exact: true }).fill(max);
  };
  await policy(1);
  await page.getByRole("switch", { name: "Rotate on a schedule" }).click();
  await range("2h", "1h");
  await visible("shortest time exceeds");
  await range("", "1h");
  await visible("Enter durations such as");
  await range("soon", "1h");
  await visible("Enter durations such as");
  await range("1m", "8d");
  await visible("within 7 days");
  await range("90", "1h30m");
  await policy(2);
  await page.getByRole("switch", { name: "Also switch when degraded" }).click();
  data.policy.revision++;
  await page.clock.fastForward(5100);
  await visible("Configuration changed elsewhere");
  await click("Discard");
  await page.clock.fastForward(5100);
  await visible("Revision 43");
  await policy(1);
  await page.getByRole("switch", { name: "Rotate on a schedule" }).click();
  await range("10m", "1d1h1m5s");
  await tab("Exits");
  await click("Move fra-02 up");
  await page.getByRole("switch", { name: "Enable lon-04" }).click();
  await tab("Warm pool");
  await page.getByLabel("Max warm exits").fill("2");
  await page.getByRole("switch", { name: "Replace degraded exits" }).click();
  await tab("Exits");
  await visible("Cold standby");
  await click("Configuration");
  await click("Health & limits");
  await fill(0, 0);
  await visible("positive whole");
  await fill(0, 1);
  await visible("probe timeout must be shorter");
  await fill(0, 6);
  await fill(4, 800);
  await fill(5, 100);
  await visible("per-exit limit exceeds");
  await fill(5, 4000);
  await visible("Experimental");
  await page.getByRole("switch", { name: "Seamless exit changes" }).click();
  await click("Review changes");
  await visible("Validation passed");
  await visible("Treat degraded exits as failed");
  await visible("Seamless exit changes");
  nextError = 422;
  await click("Apply revision 44");
  await visible("outside the allowed range");
  await click("Apply revision 44");
  await visible("Revision 44 applied");
  assert.deepEqual(data.policy.disabled, ["lon-04"]);
  assert.equal(data.policy.order[0], "fra-02");
  assert.equal(data.policy.policy, "random");
  assert.equal(data.policy.tuning.handover, true);
  assert.deepEqual(
    [data.policy.tuning.min, data.policy.tuning.max, data.policy.tuning.warm],
    [600, 90065, 2],
  );
  await visible("Reconnects each connection after 10m–1d1h1m5s");
  await click("Review rollback");
  await click("Apply revision 45");
  await visible("Revision 45 applied");
  assert.equal(data.policy.policy, "round_robin");
  // Long lists: cold exits fold on the overview, and order gets filters and jumps.
  const saved = JSON.parse(JSON.stringify(data));
  const cities = ["Oslo", "Paris", "Rome", "Riga", "Kyiv", "Bern", "Lima"];
  data.exits.push(
    ...cities.map((city, k) => ({
      state: k ? "Cold" : "Degraded",
      health: k ? "Warming" : "Degraded",
      handover: !k,
      worker: {
        ...data.exits[0].worker,
        id: city.toLowerCase() + "-01",
        city,
        count: 0,
        ms: null,
        history: [],
      },
    })),
  );
  data.policy.order = data.exits.map((e) => e.worker.id);
  data.policy.tuning.warm = 5;
  data.policy.revision++;
  await page.clock.fastForward(5100);
  await visible("6 cold exits");
  await visible("Next to start: paris-01, rome-01, riga-01");
  await page.locator(".coldsum").click();
  await visible("lima-01");
  await visible("Hide cold exits");
  await page.locator(".coldsum").click();
  await page.getByText("oslo-01").click();
  await visible("A recent probe failed or responses are slow");
  await visible("Changing tunnels");
  data.policy.tuning.degraded = true;
  data.policy.revision++;
  await page.clock.fastForward(5100);
  await visible("when no healthy exit is left");
  await page.locator(".side").nth(6).click();
  await visible("Cold standby");
  await click("Pools");
  await tab("Exits");
  await visible("11 exits · 5 warm");
  await click("Cold 6");
  await visible("paris-01");
  await click("Off 0");
  await visible("No exits match.");
  await click("Warm 5");
  await click("All 11");
  await page.getByLabel("Filter exits").fill("RIGA");
  await visible("riga-01");
  await page.getByLabel("Filter exits").fill("");
  const position = (id) =>
    page.getByRole("button", { name: "Position of " + id });
  await position("lima-01").click();
  await page.keyboard.type("1");
  await page.keyboard.press("Enter");
  await click("Move rome-01 to top");
  await click("Move ams-01 to bottom");
  await position("paris-01").click();
  await page.keyboard.type("x");
  await page.keyboard.press("Enter");
  await position("paris-01").click();
  await page.keyboard.press("Escape");
  await position("paris-01").click();
  await page.getByLabel("Filter exits").click();
  await click("Review changes");
  await visible("rome-01 → lima-01");
  await click("Discard");
  Object.assign(data, saved);
  data.policy.revision = 48;
  await page.clock.fastForward(5100);
  await visible("Revision 48");

  // Pools and rules: group exits, route by rules and test destinations.
  const flat = structuredClone(data.policy);
  const side = (name) => page.locator(".side", { hasText: name }).click();
  const target = (name) =>
    page.locator(".targets button", { hasText: name }).click();
  const pick = (name) =>
    page.locator(".picklist button", { hasText: name }).click();
  const chip = async (label, value) => {
    await page.getByLabel(label, { exact: true }).fill(value);
    await page.keyboard.press("Enter");
  };
  const ruleName = page.getByLabel("Name", { exact: true });
  const poolName = page.getByLabel("Pool name");
  const deleteButton = page.getByRole("button", {
    name: "Delete",
    exact: true,
  });
  const defaultRoute = page.getByLabel("Default route", { exact: true });
  await click("Rules");
  await visible("Group exits into pools");
  await page.locator(".rule.def", { hasText: "Round robin" }).waitFor();
  await visible("48,117");
  await page.getByLabel("Destination", { exact: true }).fill("example.com");
  await click("Test");
  await visible("No rule matches");
  assert.equal(lastRoute.client, null);
  assert.deepEqual(lastRoute.policy.pools, []);
  await click("Add rule");
  await ruleName.fill("  ");
  await click("Done");
  await visible("Give each rule a name.");
  await page.getByRole("button", { name: /^Edit\s*$/ }).click();
  await visible("Edit rule 1");
  assert.equal(
    await page.locator(".targets button", { hasText: "A pool" }).count(),
    0,
  );
  await target("One exit");
  await pick("fra-02");
  await page.getByRole("radio").nth(1).check();
  await ruleName.fill("Pinned");
  await click("Done");
  await visible("If down: default route");
  routeResult = 0;
  await page.getByLabel("Client IP").fill("10.0.0.1");
  await click("Test");
  await visible("Rule 1 · Pinned");
  assert.equal(lastRoute.client, "10.0.0.1");
  nextError = 422;
  await click("Test");
  await visible("Check the destination, port and client IP");
  // The first pool takes every exit and becomes the default route.
  await click("Create a pool");
  await poolName.press("Escape");
  await visible("4 exits · Round robin");
  await tab("Exits");
  await click("New pool");
  await poolName.fill("New pool");
  await visible("Another pool has this name");
  await poolName.fill("Tor");
  await click("Save name");
  await visible("No exits in this pool yet.");
  await click("New pool");
  await poolName.press("Escape");
  await visible("New pool 2");
  await deleteButton.click();
  assert.equal(await page.locator(".side").count(), 2);
  await side("New pool");
  assert.ok(await deleteButton.isDisabled());
  await click("Rename");
  await poolName.fill("Clearnet");
  await click("Save name");
  await page.getByLabel("Move lon-04 to another pool").selectOption("1");
  await side("Tor");
  await page.getByLabel("Move an exit here").selectOption("2");
  await visible("hel-03");
  await tab("Rotation");
  await policy(1);
  await page.getByRole("switch", { name: "Rotate on a schedule" }).click();
  await range("5m", "20m");
  await tab("Warm pool");
  await page.getByLabel("Max warm exits").fill("1");
  await tab("Exits");
  await visible("Cold standby");
  await tab("Health checks");
  await chip("Health check targets", "check.example.org:443");
  await page.getByLabel("Probe timeout").fill("9");
  await visible("Tor: The probe timeout must be shorter");
  await page.getByLabel("Probe timeout").fill("2");
  await page.getByLabel("Degraded above").fill("800");
  await click("New pool");
  await poolName.fill("Spare");
  await click("Save name");
  // Rules send to pools, single exits, the default route or nowhere.
  await click("Rules");
  await click("Add rule");
  await pick("Tor");
  await chip("Destinations", "*.onion");
  await chip("Ports", "80");
  await chip("Clients", "10.0.0.0/8");
  await chip("Countries", "NL");
  await page.getByRole("radio").nth(1).check();
  await ruleName.fill("Onion");
  await page.locator(".edfoot select").selectOption("0");
  await click("Done");
  await visible("If down: default route");
  await click("Edit Pinned");
  for (const t of ["A pool", "Default route", "Block", "One exit"])
    await target(t);
  await click("Cancel");
  await click("Edit Onion");
  await page.getByRole("switch", { name: "Rule on" }).click();
  await click("Done");
  await visible("Onion · Off");
  await click("Move Onion down");
  await click("Move Onion up");
  await click("Pools");
  await side("Tor");
  await visible("Rule 1");
  assert.ok(await deleteButton.isDisabled());
  await click("Rename");
  await poolName.fill("Tor exits");
  await click("Save name");
  await click("Rules");
  await visible("Tor exits");
  await defaultRoute.selectOption("-1");
  await page.locator(".rule.def .fb", { hasText: "—" }).waitFor();
  await defaultRoute.selectOption("2");
  await click("Pools");
  await side("Spare");
  assert.ok(await deleteButton.isDisabled());
  await click("Rules");
  await defaultRoute.selectOption("0");
  // A rule left pointing at a deleted pool is caught before review.
  await click("Add rule");
  await pick("Spare");
  await ruleName.fill("Temp");
  await click("Pools");
  await side("Spare");
  await deleteButton.click();
  await click("Rules");
  await click("Done");
  await visible("Rule 3 sends to a pool that no longer exists.");
  await click("Edit Temp");
  await click("Delete rule");
  await click("Pools");
  await click("New pool");
  await poolName.fill("Spare");
  await click("Save name");
  await click("Rules");
  routeResult = null;
  await click("Test");
  await page.locator(".verdict", { hasText: "Clearnet" }).waitFor();
  // Clients are labelled at once, and a rule can start from one.
  data.clients.push({
    address: "2001:db8::7",
    name: "",
    sessions: 0,
    connections: 2,
    blocked: 1,
    bytes: 900,
    first: data.now - 100,
    last: data.now - 30,
    route: "Onion",
  });
  await click("Edit Onion");
  await chip("Clients", "10.20.0.31");
  await chip("Clients", "2001:db8::/32");
  await page.locator(".chips code.named", { hasText: "laptop" }).waitFor();
  await click("Match client 10.20.0.14");
  await click("Done");
  await page.clock.fastForward(5100);
  await click("Clients");
  await visible("2 active · 5 known");
  await visible("Just now");
  await visible("4m ago");
  await click("Label 10.20.0.52");
  const clientLabel = page.getByLabel("Client label");
  await clientLabel.fill("printer");
  await clientLabel.press("Escape");
  await click("Label 10.20.0.52");
  await clientLabel.fill("printer ");
  nextError = 422;
  await click("Save");
  await visible("Use a label of up to 32 characters");
  await click("Save");
  await visible("10.20.0.52 is now labelled printer.");
  await click("Label 10.20.0.52");
  await clientLabel.fill("");
  await click("Save");
  await visible("Removed the label from 10.20.0.52.");
  await click("Label 10.20.0.9");
  await click("Cancel");
  await click("Add a rule for 2001:db8::7");
  assert.equal(await ruleName.inputValue(), "2001:db8::7");
  await click("Cancel");
  await click("Clients");
  await click("Add a rule for 10.20.0.9");
  assert.equal(await ruleName.inputValue(), "phone");
  await click("Cancel");
  // A pool's own connect budget shows in the review and is saved.
  await click("Pools");
  await page.locator("button", { hasText: "Tor exits" }).first().click();
  await tab("Health checks");
  await page.getByLabel("Connect budget").fill("45");
  await click("Review changes");
  await visible("laptop (10.20.0.31)");
  await visible("connect 45s");
  for (const t of [
    "New pool Clearnet",
    "New pool Tor exits",
    "New pool Spare",
    "Rule 2",
    "Random, 5m–20m · warm 1 · checks 5s/2s/2/2/800 · check.example.org:443",
  ])
    await visible(t);
  data.active = ["lon-04"];
  await click("Apply revision 49");
  await visible("Revision 49 applied");
  assert.deepEqual(
    data.policy.pools.map((p) => [p.name, p.exits]),
    [
      ["Clearnet", ["ams-01", "fra-02"]],
      ["Tor exits", ["lon-04", "hel-03"]],
      ["Spare", []],
    ],
  );
  assert.deepEqual(data.policy.default_route, { pool: "Clearnet" });
  assert.deepEqual(data.policy.rules[0].to, { pool: "Tor exits" });
  assert.equal(data.policy.pools[1].rotation.min, 300);
  assert.equal(data.policy.pools[1].rotation.budget, 45);
  assert.equal(data.policy.pools[0].rotation.budget, 0);
  await visible("Exits by pool");
  await visible("3 pools · 2 rules");
  await visible("Unused");
  await visible("Active");
  // Hits belong to applied rules. An edited rule shows none.
  await click("Rules");
  await page.locator(".hits", { hasText: "20" }).waitFor();
  await click("Edit Pinned");
  await ruleName.fill("Pinned exit");
  await target("Default route");
  await click("Done");
  await page.locator(".hits", { hasText: "—" }).waitFor();
  await click("Pools");
  await side("Tor exits");
  await tab("Exits");
  await visible("Active");
  await tab("Rotation");
  await policy(2);
  await tab("Exits");
  await page.getByLabel("Move hel-03 to another pool").selectOption("0");
  await side("Spare");
  await deleteButton.click();
  await click("Review changes");
  for (const t of [
    "Pool Tor exits",
    "Members of Tor exits",
    "Removed pool Spare",
    "Pinned exit: anything → Default route",
  ])
    await visible(t);
  await click("Discard");
  // Deleting the last pool returns every exit to one rotation.
  await click("Rules");
  for (const name of ["Onion", "Pinned"]) {
    await click("Edit " + name);
    await click("Delete rule");
  }
  await click("Pools");
  await side("Spare");
  await deleteButton.click();
  await side("Tor exits");
  for (const id of ["lon-04", "hel-03"])
    await page.getByLabel("Move " + id + " to another pool").selectOption("0");
  await deleteButton.click();
  await deleteButton.click();
  await visible("All exits");
  await tab("Health checks");
  await click("Edit them under Health & limits");
  await visible("Tunnel health");
  await click("Review changes");
  await visible("Removed pool Clearnet");
  await visible("Default routeClearnetAll exits");
  await click("Discard");
  data.policy = { ...flat, revision: data.policy.revision + 1 };
  data.hits = [48117];
  data.active = [];
  await page.clock.fastForward(5100);
  await visible("Revision 50");

  // Exit selection: order, location diversity and its data warnings, speed.
  const places = structuredClone(data.exits);
  const select = (name) =>
    page.locator(".choices > button", { hasText: name }).click();
  const labelled = (name) => page.getByLabel(name);
  await click("Pools");
  await tab("Selection");
  await select("Location diversity");
  await click("A different continent");
  await visible(
    "All of your exits are on one continent. A different country is used instead.",
  );
  await page.locator(".pool-tabs .num.warn").waitFor();
  await click("A different city");
  await visible("Every exit has the location this level needs.");
  await click("A different country");
  await select("Speed");
  await click("Fastest only");
  await visible("Every new connection goes to the fastest usable exit.");
  for (const [every, size, url, problem] of [
    ["30s", 10, "https://a.example/x", "Test speed between every 1m"],
    ["8d", 10, "https://a.example/x", "Test speed between every 1m"],
    ["1h", 0, "https://a.example/x", "Download between 1 and 1000 MB"],
    ["1h", 1001, "https://a.example/x", "Download between 1 and 1000 MB"],
    ["1h", 25, "http://a.example/x", "Enter an https:// URL"],
  ]) {
    await labelled("Test every").fill(every);
    await labelled("Download up to").fill(String(size));
    await labelled("Speed test URL").fill(url);
    await visible(problem);
  }
  await labelled("Speed test URL").fill("https://speed.example.net/25MB.bin");
  await labelled("Skip exits below").fill("20");
  await click("Review changes");
  await visible("Exit selection");
  await visible(
    "Fastest exit · test every 1h · 25 MB · skip below 20 Mbps · https://speed.example.net/25MB.bin",
  );
  await click("Apply revision 51");
  await visible("Revision 51 applied");
  assert.equal(data.policy.tuning.select, "speed");
  assert.deepEqual(data.policy.tuning.speed, {
    url: "https://speed.example.net/25MB.bin",
    every: 3600,
    size: 25,
    prefer: "fastest",
    floor: 20,
  });
  // Measured speeds show beside each exit.
  Object.assign(data.exits[0].worker, { speed: 92.4, tested: data.now - 300 });
  await page.clock.fastForward(5100);
  await click("Pools");
  await visible("Round robin · fastest");
  await tab("Selection");
  await visible("92 Mbps");
  await visible("tested 5m ago");
  await visible("Untested");
  await click("Share by speed");
  await visible("Faster exits come round more often");
  await labelled("Skip exits below").fill("0");
  await tab("Exits");
  await visible("92 Mbps");
  await click("Review changes");
  await visible(
    "Shared by speed · test every 1h · 25 MB · no floor · https://speed.example.net/25MB.bin",
  );
  await click("Discard");
  // Missing or uniform locations explain how diversity falls back.
  await click("Pools");
  await tab("Selection");
  await select("Location diversity");
  await visible("Round robin · different country");
  const locate = async (list, level, notes) => {
    list.forEach(([city, country, continent], k) =>
      Object.assign(data.exits[k], {
        continent,
        worker: { ...data.exits[k].worker, city, country },
      }),
    );
    await page.clock.fastForward(5100);
    await click("A different " + level);
    for (const n of notes) await visible(n);
  };
  await locate(
    [
      ["", "nl", "Europe"],
      ["Frankfurt", "de", "Europe"],
      ["", "fi", "Europe"],
      ["Tokyo", "jp", "Asia"],
    ],
    "city",
    ["Not all of your exits have a city defined: 2 of 4 are missing one."],
  );
  await locate(
    [
      ["", "de", "Europe"],
      ["", "de", "Europe"],
      ["", "de", "Europe"],
      ["", "de", "Europe"],
    ],
    "city",
    [
      "None of your exits have a city defined.",
      "Any exit may follow any other.",
    ],
  );
  await locate(
    [
      ["Berlin", "de", "Europe"],
      ["Munich", "de", "Europe"],
      ["Lab", "xx", null],
      ["Paris", "", null],
    ],
    "continent",
    [
      "Not all of your exits have a country defined: 1 of 4 is missing one.",
      "Some of your exits have a country code with no known continent: 1 of 4.",
      "All of your exits are on one continent. A different country is used instead.",
    ],
  );
  await locate(
    [
      ["Berlin", "de", "Europe"],
      ["Munich", "de", "Europe"],
      ["Hamburg", "de", "Europe"],
      ["Cologne", "de", "Europe"],
    ],
    "country",
    ["All of your exits are in one country. A different city is used instead."],
  );
  await locate(
    [
      ["", "", null],
      ["", "", null],
      ["", "", null],
      ["", "", null],
    ],
    "country",
    [
      "None of your exits have a country defined.",
      "Any exit may follow any other.",
    ],
  );
  // A pool's notes speak of its own exits.
  await click("New pool");
  await poolName.press("Escape");
  await tab("Selection");
  await visible("None of the exits in this pool have a country defined.");
  await click("New pool");
  await poolName.press("Escape");
  await tab("Selection");
  await select("Location diversity");
  await visible("Diversity needs at least two exits.");
  await click("Discard");
  data.exits = places;
  await page.clock.fastForward(5100);
  for (const status of [200, 403]) {
    delay = true;
    const pending = page.waitForRequest("**/api/status");
    await page.clock.fastForward(5100);
    await pending;
    await page.clock.fastForward(5100);
    await click("Sign out");
    delay = false;
    await response.fulfill({ status, json: data });
    await page.locator("button:enabled").first().waitFor();
    assert.equal(await page.locator("[role=alert]").count(), 0);
    await fill(0, "test-token");
    await click("Sign in");
    await visible("Gateway overview");
  }
  await click("Exits");
  await visible("Web editing is disabled");
  assert.equal(await page.getByText("Add exit").count(), 0);
  // Without web editing, dropped files are ignored.
  await dropFiles([["ignored.conf", "x"]]);
  assert.equal(await page.getByRole("dialog").count(), 0);
  data.web_exits = true;
  data.wireproxy = true;
  await page.clock.fastForward(5100);
  await visible("Defined at startup");
  await click("Add exit");
  data.policy.revision++;
  await page.clock.fastForward(5100);
  await visible("Exits changed elsewhere");
  await click("Add exit");
  await click("Cancel");
  data.exits = [];
  data.policy.order = [];
  data.policy.revision++;
  await page.clock.fastForward(5100);
  await visible("No exits configured");
  await click("Add exit");
  await page.getByLabel("Exit ID").fill("demo");
  await page.locator("textarea").fill("synthetic profile");
  await page
    .getByLabel("Worker type")
    .selectOption({ label: "External SOCKS5" });
  await page.getByLabel("SOCKS address").fill("127.0.0.1:19000");
  const credentials = page.getByLabel("SOCKS credentials");
  assert.equal(await credentials.inputValue(), "");
  assert.equal(await credentials.evaluate((el) => el.required), false);
  nextError = 422;
  await click("Save exit");
  await visible("Check the exit ID");
  await click("Save exit");
  await visible("Exit pool updated");
  await click("Edit exit");
  assert.equal(data.exits[0].has_credentials, false);
  await credentials.fill("dummy:example-password");
  await click("Save exit");
  await click("Edit exit");
  assert.equal(await credentials.inputValue(), "");
  await visible("Leave blank to keep");
  await page.getByLabel("City").fill("Tokyo");
  await click("Save exit");
  await visible("Tokyo");
  assert.equal(data.exits[0].has_credentials, true);
  await click("Edit exit");
  await page.getByLabel("SOCKS address").fill("proxy.example.org:1080");
  assert.equal(await credentials.evaluate((el) => el.required), true);
  await page.getByLabel("Remove saved credentials").check();
  assert.ok(await credentials.isDisabled());
  await click("Save exit");
  await visible("proxy.example.org:1080");
  assert.equal(data.exits[0].has_credentials, false);
  await click("Remove");
  await click("Confirm removal");
  await visible("No exits configured");

  // Proxies to overlay networks: presets, a dedicated pool and rule, isolation.
  Object.assign(data.policy, {
    pools: [],
    rules: [],
    default_route: "default",
  });
  await page.clock.fastForward(5100);
  await click("Add exit");
  await page
    .getByLabel("Worker type")
    .selectOption({ label: "External SOCKS5" });
  const network = page.getByLabel("Network");
  const socks = page.getByLabel("SOCKS address");
  const exitId = page.getByLabel("Exit ID");
  await network.selectOption({ label: "Tor" });
  assert.equal(await socks.inputValue(), "127.0.0.1:9050");
  assert.equal(await exitId.inputValue(), "tor");
  assert.equal(
    await page.getByLabel("Stream isolation").inputValue(),
    "client",
  );
  await visible("Each client gets its own made-up SOCKS login");
  await visible("move to a new pool named Main");
  await page.getByLabel("Use only for some destinations").uncheck();
  await visible("Tor and I2P connect slowly");
  await page.getByLabel("Use only for some destinations").check();
  await visible("The gateway refuses host names");
  // Values a preset filled follow the next preset. Typed values stay.
  await network.selectOption({ label: "I2P" });
  assert.equal(await socks.inputValue(), "127.0.0.1:4447");
  assert.equal(await exitId.inputValue(), "i2p");
  await exitId.fill("eepsites");
  await socks.fill("i2pd:4447");
  await network.selectOption({ label: "FIPS" });
  assert.equal(await socks.inputValue(), "i2pd:4447");
  assert.equal(await exitId.inputValue(), "eepsites");
  await network.selectOption({ label: "Other SOCKS5" });
  await visible("joins the default route's pool");
  const only = page.getByLabel("Use only for some destinations");
  await only.check();
  assert.ok(await button("Save exit").isDisabled());
  await network.selectOption({ label: "I2P" });
  assert.ok(await button("Save exit").isEnabled());
  await click("Save exit");
  await visible("Connections to *.i2p now use the I2P pool");
  assert.deepEqual(lastExit.change.route, {
    pool: "I2P",
    hosts: ["*.i2p"],
    probes: ["reg.i2p:80"],
    rotation: { budget: 60, timeout: 30, interval: 60 },
  });
  await visible("Stream isolation");
  // The city and country editor keeps the exit's isolation.
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.type("Lyon");
  await page.keyboard.press("Enter");
  await visible("City updated");
  assert.equal(lastExit.change.exit.isolate, "off");
  // The gateway made a pool for the proxy, so the next one says nothing of Main.
  data.policy.pools = [
    {
      name: "I2P",
      policy: "failover",
      rotation: { ...data.policy.tuning, budget: 60 },
      probes: ["reg.i2p:80"],
      exits: [],
    },
  ];
  data.allow_domains = true;
  await page.clock.fastForward(5100);
  await click("Add exit");
  await page
    .getByLabel("Worker type")
    .selectOption({ label: "External SOCKS5" });
  await network.selectOption({ label: "Tor" });
  await socks.fill("tor:9050");
  assert.equal(
    await page.getByText("The gateway refuses host names").count(),
    0,
  );
  assert.equal(
    await page.getByText("move to a new pool named Main").count(),
    0,
  );
  await click("Save exit");
  await visible("Per client");
  assert.equal(lastExit.change.exit.isolate, "client");
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.type("Oslo");
  await page.keyboard.press("Enter");
  await visible("City updated");
  assert.equal(lastExit.change.exit.isolate, "client");
  await click("Remove");
  await click("Confirm removal");
  await visible("eepsites");
  await click("Remove");
  await click("Confirm removal");
  await visible("No exits configured");

  // Import: read, check and confirm several profiles in one dialog.
  const big = "#".repeat(70 * 1024);
  await choose("Import profiles", [
    conf("mullvad-se-sto-wg-001.conf", { peer: "p1" }),
    conf("copy of mullvad-se-sto-wg-001.conf", { peer: "p1" }),
    conf("my-home-tunnel.conf", { key: "k2" }),
    conf("plain.conf", { key: "k3" }),
    {
      name: "notes.conf",
      mimeType: "text/plain",
      buffer: Buffer.from("hello"),
    },
    { name: "big.conf", mimeType: "text/plain", buffer: Buffer.from(big) },
    {
      name: "broken.zip",
      mimeType: "application/zip",
      buffer: Buffer.from("PK"),
    },
    {
      name: "huge.zip",
      mimeType: "application/zip",
      buffer: Buffer.alloc(8 * 1024 * 1024 + 1),
    },
    {
      name: "proton.zip",
      mimeType: "application/zip",
      buffer: Buffer.from(
        await zip([
          ["configs/", ""],
          ["__MACOSX/configs/._wg-NL-FREE-12.conf", "x"],
          [
            "configs/wg-NL-FREE-12.conf",
            profile({ key: "k4", note: "# NL-FREE#12" }),
            8,
          ],
          ["configs/readme.txt", "hello"],
          ["configs/odd.conf", "x", 12],
          ["configs/stored.conf", big],
        ]),
      ),
    },
  ]);
  const dialog = page.getByRole("dialog");
  await dialog.getByText("Same key and peer as another file").waitFor();
  for (const text of [
    "Not a WireGuard profile or too large",
    "From profile",
    "From file name",
    "Not detected",
  ])
    await dialog.getByText(text).first().waitFor();
  assert.equal(await dialog.getByText("This file is skipped").count(), 7);
  const field = (name) => (file) =>
    page.locator(`[aria-label="${name} for ${file}"]`);
  const [id, country, city] = ["Exit ID", "Country", "City"].map(field);
  assert.equal(
    await id("mullvad-se-sto-wg-001.conf").inputValue(),
    "se-sto-001",
  );
  assert.equal(await id("wg-NL-FREE-12.conf").inputValue(), "nl-12");
  assert.equal(await country("wg-NL-FREE-12.conf").inputValue(), "Netherlands");
  assert.equal(
    await city("mullvad-se-sto-wg-001.conf").inputValue(),
    "Stockholm",
  );
  await id("my-home-tunnel.conf").fill("bad id!");
  await visible("Use 1–48 letters");
  await id("my-home-tunnel.conf").fill("se-sto-001");
  await visible("This ID is already used");
  assert.ok(
    await page.getByRole("button", { name: /^Import 4 exits$/ }).isDisabled(),
  );
  await id("my-home-tunnel.conf").fill("home");
  // A known city fills in a missing country. Free text is kept as typed.
  await city("my-home-tunnel.conf").fill("genev");
  await page.keyboard.press("Enter");
  assert.equal(
    await country("my-home-tunnel.conf").inputValue(),
    "Switzerland",
  );
  await dialog.getByText("Edited").first().waitFor();
  await city("plain.conf").fill("Smallville");
  await page.keyboard.press("Enter");
  assert.equal(await country("plain.conf").inputValue(), "");
  await city("wg-NL-FREE-12.conf").fill("Rotterdam");
  await page.keyboard.press("Enter");
  assert.equal(await country("wg-NL-FREE-12.conf").inputValue(), "Netherlands");
  // Arrow keys, filtering by prefix and substring, and pointer choice.
  await country("plain.conf").fill("zzz");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  assert.equal(await country("plain.conf").inputValue(), "");
  await country("plain.conf").fill("ger");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  assert.equal(
    await page.locator("[role=option][aria-selected=true]").innerText(),
    "Nigeria\nNG",
  );
  await page.getByRole("option", { name: /Germany/ }).hover();
  await page.getByRole("option", { name: /Germany/ }).click();
  assert.equal(await country("plain.conf").inputValue(), "Germany");
  await country("plain.conf").click();
  await page.keyboard.press("Enter");
  assert.equal(await country("plain.conf").inputValue(), "Germany");
  // Leaving a field keeps typed text in free fields and resets the others.
  await country("plain.conf").fill("Fran");
  await city("plain.conf").fill("Hamburg ");
  await id("plain.conf").click();
  assert.equal(await country("plain.conf").inputValue(), "Germany");
  assert.equal(await city("plain.conf").inputValue(), "Hamburg");
  await city("plain.conf").click();
  await page.keyboard.press("Tab");
  await city("plain.conf").fill("");
  await page.keyboard.press("Enter");
  for (const file of ["big.conf", "notes.conf"])
    await page.getByRole("button", { name: "Leave out " + file }).click();
  await page.keyboard.press("Escape");
  assert.equal(await dialog.count(), 0);
  // An archive without profiles opens nothing.
  await choose("Import profiles", [
    {
      name: "empty.zip",
      mimeType: "application/zip",
      buffer: Buffer.from(await zip([["readme.txt", "hello"]])),
    },
  ]);
  assert.equal(await dialog.count(), 0);
  // Dropping works anywhere on the page. Other drags are ignored.
  await dropFiles([["x.conf", "x"]], "dragover");
  await visible("Drop to import WireGuard profiles");
  await page.locator(".dropping").dispatchEvent("dragleave");
  await dropFiles([], "dragover");
  await page.locator("main.wrap").dispatchEvent("dragleave");
  await page.locator("main.wrap").dispatchEvent("drop");
  assert.equal(await dialog.count(), 0);
  await dropFiles([
    ["mullvad-se-sto-wg-001.conf", profile({ peer: "p1" })],
    ["my-home-tunnel.conf", profile({ key: "k2" })],
  ]);
  await id("my-home-tunnel.conf").fill("home");
  nextError = 422;
  await page.getByRole("button", { name: "Import 2 exits" }).click();
  await dialog.getByText("The gateway refused the import").waitFor();
  await page.getByRole("button", { name: "Import 2 exits" }).click();
  await visible("Imported 2 exits");
  assert.deepEqual(
    data.exits.map((e) => [e.worker.id, e.worker.country, e.web_socks]),
    [
      ["se-sto-001", "se", "127.0.0.1:12000"],
      ["home", "", "127.0.0.1:12001"],
    ],
  );

  // Country and city change in place from the exit header.
  await page.getByRole("button", { name: "Change country" }).first().click();
  await page.keyboard.type("ger");
  await page.keyboard.press("Enter");
  await visible("Country updated. The exit kept running.");
  assert.equal(data.exits[0].worker.country, "de");
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.press("Escape");
  assert.equal(await page.locator(".place-pop").count(), 0);
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.type("Berlin");
  nextError = 409;
  await page.keyboard.press("Enter");
  await visible("Revision conflict");
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.type("Berlin");
  await page.keyboard.press("Enter");
  await visible("City updated");
  await page.getByRole("button", { name: "Change country" }).first().click();
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Enter");
  await visible("Set country");
  await page.getByRole("button", { name: "Change city" }).click();
  await page.keyboard.type("Oslo");
  await page.keyboard.press("Enter");
  await visible("Norway");
  // An ID in the pool is refused, and the pool holds at most 128 exits.
  await choose("Import profiles", [conf("se-sto.conf", { key: "k5" })]);
  await id("se-sto.conf").fill("home");
  await visible("This ID is already used");
  await id("se-sto.conf").fill("extra");
  await country("se-sto.conf").fill("");
  await page.keyboard.press("Enter");
  await city("se-sto.conf").click();
  await page.getByRole("option", { name: /Berlin/ }).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Import 1 exit" }).click();
  await visible("Imported 1 exit.");
  await choose(
    "Import profiles",
    Array.from({ length: 126 }, (_, i) =>
      conf(`bulk-${i}.conf`, { key: "b" + i }),
    ),
  );
  await visible("The pool holds at most 128 exits.");
  await page.getByRole("button", { name: "Close" }).click();
  await choose("Import profiles", [conf("solo.conf", { key: "k6" })]);
  await page.getByRole("button", { name: "Leave out solo.conf" }).click();
  assert.equal(await dialog.count(), 0);
  await choose("Import profiles", [conf("again.conf", { key: "k7" })]);
  await page.getByRole("button", { name: "Cancel" }).click();
  // Mullvad: browse relays, select with mouse and keyboard, and add exits.
  const mv = page.getByRole("dialog");
  const showing = (text) => mv.getByText(text).waitFor();
  const row = (host) => mv.getByRole("row").filter({ hasText: host });
  const add = (n) =>
    mv.getByRole("button", { name: n === 1 ? "Add 1 exit" : `Add ${n} exits` });
  mvError = 502;
  await click("Browse Mullvad");
  await visible("Mullvad could not be reached");
  await mv.getByRole("button", { name: "Try again" }).click();
  await showing("Showing 134 of 135");
  assert.equal(await mv.getByLabel("Exit whose key to reuse").count(), 0);
  // Filters
  await mv.getByLabel("Search relays").fill("zurich");
  await showing("Showing 1 of 135");
  await mv.getByLabel("Search relays").fill("");
  await mv.getByLabel("Country", { exact: true }).fill("Swed");
  await page.keyboard.press("Enter");
  await showing("Showing 3 of 135");
  await mv.getByLabel("City", { exact: true }).fill("Stock");
  await page.keyboard.press("Enter");
  await mv.getByLabel("Provider").selectOption("31173");
  await showing("Showing 2 of 135");
  await mv.getByRole("button", { name: "Rented" }).click();
  await showing("No relays match these filters.");
  await page.keyboard.press("Tab");
  await mv.getByRole("grid").press("ArrowDown");
  await mv.getByRole("button", { name: "Reset filters" }).last().click();
  for (const name of ["DAITA", "10 Gbps+", "Hide added"])
    await mv.getByLabel(name).check();
  await showing("Showing 2 of 135");
  await mv.getByRole("button", { name: "Reset filters" }).click();
  await mv.getByRole("button", { name: "Mullvad-owned" }).click();
  await mv.getByRole("button", { name: "All", exact: true }).click();
  await mv.getByLabel("Online only").uncheck();
  // An offline relay cannot be chosen.
  await row("se-mma-wg-111").click({ force: true });
  await showing("0 selected");
  await mv.getByLabel("Online only").check();
  // Mouse: click, Shift-click for a range, and the header checkbox.
  await row("de-ber-wg-001").click();
  await row("nl-ams-wg-002").click({ modifiers: ["Shift"] });
  await showing("4 selected");
  await row("de-fra-wg-001").click();
  await row("de-ber-wg-001").click({ modifiers: ["Shift"] });
  await showing("2 selected");
  await mv.getByLabel("Select every relay shown").check();
  await showing("134 selected");
  await mv.getByLabel("Select every relay shown").uncheck();
  await showing("0 selected");
  await mv.getByRole("button", { name: "Select all shown" }).click();
  await mv.getByRole("button", { name: "Clear" }).click();
  await mv.getByRole("button", { name: "One per city" }).click();
  await showing("7 selected");
  await mv.getByRole("button", { name: "Invert" }).click();
  await showing("127 selected");
  await visible("The pool has room for");
  await mv.getByRole("button", { name: "Clear" }).click();
  // Keyboard: arrows move, Space toggles, Shift extends, Ctrl or Cmd+A.
  const grid = mv.getByRole("grid");
  await grid.focus();
  for (const key of ["Space", "ArrowDown", "Shift+ArrowDown", "ArrowUp"])
    await grid.press(key);
  await showing("3 selected");
  await grid.press("Shift+ArrowDown");
  await grid.press("Shift+Space");
  await showing("2 selected");
  for (const key of ["Control+a", "x", "a"]) await grid.press(key);
  await showing("134 selected");
  await mv.getByRole("button", { name: "Clear" }).click();
  await grid.press("Meta+a");
  await showing("134 selected");
  await mv.getByLabel("Search relays").fill("stockholm");
  await showing("(132 more hidden by filters)");
  await mv.getByLabel("Selected only").check();
  await mv.getByLabel("Selected only").uncheck();
  await mv.getByRole("button", { name: "Clear" }).click();
  await mv.getByLabel("Search relays").fill("");
  // Sorting
  await mv.getByRole("button", { name: "Relay" }).click();
  await mv.getByRole("button", { name: "Relay" }).click();
  assert.equal(
    await mv.locator(".relay:not(.head) code").first().innerText(),
    "us-nyc-wg-524",
  );
  await mv.getByRole("button", { name: "Speed" }).click();
  // Account: checked against Mullvad, kept only in this dialog.
  await row("de-ber-wg-001").click();
  await row("de-fra-wg-005").click();
  assert.ok(await add(2).isDisabled());
  const number = mv.getByLabel("Mullvad account number");
  await number.fill("1234");
  assert.ok(await mv.getByRole("button", { name: "Check" }).isDisabled());
  await number.fill("1234 5678 9012 3456");
  await mv.getByRole("button", { name: "Show account number" }).click();
  await mv.getByRole("button", { name: "Hide account number" }).click();
  mvError = 412;
  await mv.getByRole("button", { name: "Check" }).click();
  await showing("Mullvad does not recognise that account number.");
  account = {
    expiry: "2999-01-01T00:00:00+00:00",
    max_devices: 5,
    devices: ["a", "b", "c", "d", "e"],
  };
  await mv.getByRole("button", { name: "Check" }).click();
  await showing("5 of 5 devices used");
  assert.ok(await add(2).isDisabled());
  // A full account points at a key it already has, which needs no slot.
  await mv.getByRole("button", { name: "use a key you already have" }).click();
  await showing("The key goes to the gateway once");
  const ownKey = mv.getByLabel("WireGuard private key");
  const ownAddress = mv.getByLabel("Tunnel address");
  const keyFile = mv.locator("input[type=file]");
  const secretKey = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
  await ownKey.fill("not a key");
  await ownAddress.fill("10.64.0.9/32");
  assert.ok(await add(2).isDisabled());
  await mv.getByRole("button", { name: "Show private key" }).click();
  await mv.getByRole("button", { name: "Hide private key" }).click();
  await keyFile.dispatchEvent("change");
  await keyFile.setInputFiles({
    name: "empty.conf",
    mimeType: "text/plain",
    buffer: Buffer.from("[Interface]\nDNS = 10.64.0.1\n"),
  });
  await showing("That file has no PrivateKey and Address.");
  await ownAddress.fill("10.64.0.9/32");
  assert.equal(await mv.getByText("That file has no").count(), 0);
  await keyFile.setInputFiles({
    name: "empty.conf",
    mimeType: "text/plain",
    buffer: Buffer.from("[Interface]\n"),
  });
  await showing("That file has no PrivateKey and Address.");
  await keyFile.setInputFiles({
    name: "se-sto.conf",
    mimeType: "text/plain",
    buffer: Buffer.from(
      `[Interface]\nPrivateKey = ${secretKey}\nAddress = 10.64.0.9/32,fc00:bbbb:bbbb:bb01::9/128\nDNS = 10.64.0.1\n`,
    ),
  });
  assert.equal(await ownKey.inputValue(), secretKey);
  assert.equal(await mv.getByText("That file has no").count(), 0);
  mvError = 400;
  await add(2).click();
  await showing("The gateway refused this key.");
  await ownAddress.focus();
  await ownKey.focus();
  await mv.getByLabel("Register a new device").check();
  await number.focus();
  assert.deepEqual(lastMullvad, { account: "1234567890123456" });
  account = { ...account, devices: ["a"] };
  await number.press("Enter");
  await showing("1 of 5 devices used");
  await number.fill("1234 5678 9012 345");
  assert.equal(await mv.getByText("devices used").count(), 0);
  // An incomplete number is not checked.
  await number.press("Enter");
  assert.equal(await mv.getByText("devices used").count(), 0);
  await number.fill("1234 5678 9012 3456");
  for (const status of [422, 500]) {
    mvError = status;
    await add(2).click();
  }
  await showing("Request failed. Check the gateway.");
  await add(2).click();
  await visible("Added 2 Mullvad exits with the new device Calm Koala.");
  assert.equal(await mv.count(), 0);
  assert.equal(lastMullvad.account, "1234567890123456");
  assert.equal(lastMullvad.from, undefined);
  // Nothing about the account is kept in the browser.
  assert.deepEqual(
    await page.evaluate(() => [
      localStorage.length,
      sessionStorage.length,
      document.cookie,
      location.href,
      document.body.innerHTML.includes("1234"),
    ]),
    [0, 0, "", "http://127.0.0.1/", false],
  );
  // The new exits' key can be reused without an account number.
  await click("Browse Mullvad");
  await showing("Showing 134 of 135");
  assert.equal(await number.inputValue(), "");
  await row("de-ber-wg-001").click({ force: true });
  await showing("0 selected");
  await row("se-got-wg-101").click();
  await add(1).click();
  await visible("Added 1 Mullvad exit.");
  assert.equal(lastMullvad.from, "de-fra-wg-005");
  assert.equal(lastMullvad.account, undefined);
  await click("Browse Mullvad");
  await number.fill("1234 5678 9012 3456");
  account = { ...account, devices: ["a", "b", "c", "d", "e"] };
  await number.press("Enter");
  await mv.getByRole("button", { name: "reuse an exit's key" }).click();
  assert.equal(
    await mv
      .getByLabel("Reuse the key of an existing Mullvad exit")
      .isChecked(),
    true,
  );
  await number.focus();
  await mv.getByLabel("Exit whose key to reuse").focus();
  // A key the account already has adds exits without a new device.
  await mv.getByLabel("Search relays").fill("");
  await row("se-sto-wg-001").click();
  await mv.getByLabel("WireGuard private key").fill(secretKey);
  await mv.getByLabel("Tunnel address").fill(" 10.64.0.9/32 ");
  await add(1).click();
  await visible("Added 1 Mullvad exit.");
  assert.deepEqual(
    [
      lastMullvad.key,
      lastMullvad.address,
      lastMullvad.account,
      lastMullvad.from,
    ],
    [secretKey, " 10.64.0.9/32 ", undefined, undefined],
  );
  await click("Browse Mullvad");
  assert.equal(await mv.getByLabel("WireGuard private key").inputValue(), "");
  await page.keyboard.press("Escape");
  assert.equal(await mv.count(), 0);
  await click("Browse Mullvad");
  await mv.getByRole("button", { name: "Cancel" }).click();
  await click("Browse Mullvad");
  await mv.getByRole("button", { name: "Close" }).click();
  assert.equal(await mv.count(), 0);
  // Only the exits page takes drops.
  await click("Overview");
  await dropFiles([["x.conf", "x"]], "dragover");
  assert.equal(await page.locator(".dropping").count(), 0);
  await dropFiles([["elsewhere.conf", profile({ key: "k8" })]]);
  assert.equal(await dialog.count(), 0);
  await page.evaluate(() =>
    document.querySelector("#app").__vue_app__.unmount(),
  );
  assert.deepEqual(errors, []);
  const map = coverage.createCoverageMap(
    await page.evaluate(() => window.__coverage__),
  );
  assert.deepEqual(map.files().sort(), [
    "Console.vue",
    "Mullvad.vue",
    "Suggest.vue",
    "main.js",
  ]);
  for (const filename of map.files()) {
    const file = map.fileCoverageFor(filename);
    const summary = file.toSummary();
    for (const [id, hits] of Object.entries(file.b))
      if (hits.includes(0))
        console.error(
          "Missed branch",
          filename,
          file.branchMap[id].loc.start.line,
          hits,
        );
    for (const metric of ["statements", "lines", "functions", "branches"]) {
      const { covered, total } = summary[metric];
      console.log(filename, metric, covered, "/", total);
      assert.equal(covered, total, "Missed lines: " + file.getUncoveredLines());
    }
  }
} catch (err) {
  console.error(errors, (await page.locator("body").innerText()).slice(0, 600));
  throw err;
} finally {
  await browser.close();
}
