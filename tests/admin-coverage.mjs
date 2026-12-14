import { build } from "vite";
import { createInstrumenter } from "istanbul-lib-instrument";
import coverage from "istanbul-lib-coverage";
import { chromium } from "playwright";
import { resolve } from "node:path";
import assert from "node:assert/strict";
import { data } from "./fixture.mjs";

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
        if (id === resolve("admin/Console.vue"))
          return code.replace(
            /<script setup>([\s\S]*?)<\/script>/,
            (_, script) =>
              "<script setup>" +
              instrument.instrumentSync(script, "Console.vue") +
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
const click = (name) => page.getByRole("button", { name, exact: true }).click();
const visible = (text) => page.getByText(text).first().waitFor();
const fill = (i, value) => page.locator("input").nth(i).fill(String(value));
let nextError, delay, response;
let lastChange;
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
  if (path === "/api/change") {
    lastChange = request.postDataJSON();
    if (lastChange.action !== "probe")
      data.exits.find((e) => e.worker.id === lastChange.id).state =
        lastChange.action === "resume" ? "Ready" : "Draining";
  }
  if (path === "/api/exits") {
    const { revision, change } = request.postDataJSON();
    assert.equal(revision, data.policy.revision);
    if (change.action === "remove")
      data.exits = data.exits.filter((e) => e.worker.id !== change.id);
    else {
      const { id, city, country, socks, managed } = change.exit;
      const item = {
        worker: { id, city, country, managed, count: 0, ms: 0, history: [] },
        state: "Warming",
        health: "Warming",
        web_socks: socks,
        has_credentials:
          !change.clear_credentials &&
          Boolean(
            change.exit.secret ||
            data.exits.find((e) => e.worker.id === id)?.has_credentials,
          ),
      };
      if (change.action === "add") data.exits.push(item);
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
  if (path === "/api/policy") {
    data.policy = request.postDataJSON();
    data.policy.revision++;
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
  await click("Resume");
  await visible("fra-02 resumed");
  await click("Overview");
  await page.locator(".policyLink").click();
  for (const i of [1, 2, 3]) await page.getByRole("switch").nth(i).click();
  await visible("Keep at least one ready");
  await page.getByRole("switch").first().click();
  await visible("Enable at least one");
  await click("Discard");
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
  await click("Move fra-02 up");
  await page.getByRole("switch", { name: "Enable lon-04" }).click();
  await click("Warm pool");
  await page.getByLabel("Max warm exits").fill("2");
  await page.getByRole("switch", { name: "Replace degraded exits" }).click();
  await visible("Cold standby");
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
  await click("Review changes");
  await visible("Validation passed");
  await visible("Treat degraded exits as failed");
  nextError = 422;
  await click("Apply revision 44");
  await visible("outside the allowed range");
  await click("Apply revision 44");
  await visible("Revision 44 applied");
  assert.deepEqual(data.policy.disabled, ["lon-04"]);
  assert.equal(data.policy.order[0], "fra-02");
  assert.equal(data.policy.policy, "random");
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
  data.policy.tuning.degraded = true;
  data.policy.revision++;
  await page.clock.fastForward(5100);
  await visible("when no healthy exit is left");
  await page.locator(".side").nth(6).click();
  await visible("Cold standby");
  await click("Configuration");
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
  await page.evaluate(() =>
    document.querySelector("#app").__vue_app__.unmount(),
  );
  assert.deepEqual(errors, []);
  const map = coverage.createCoverageMap(
    await page.evaluate(() => window.__coverage__),
  );
  assert.deepEqual(map.files().sort(), ["Console.vue", "main.js"]);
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
