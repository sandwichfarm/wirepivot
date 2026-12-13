import { chromium } from "playwright";
import { readFile } from "node:fs/promises";
import assert from "node:assert/strict";
const now = 1789396200;
const ids = ["ams-01", "fra-02", "hel-03", "lon-04"];
const data = {
  endpoint: "127.0.0.1:1080",
  now,
  uptime: 1058400,
  mbps: 86.4,
  policy: {
    revision: 42,
    policy: "round_robin",
    order: ids,
    disabled: [],
    tuning: {
      total: 4096,
      limit: 1024,
      min: 15,
      max: 45,
      interval: 5,
      timeout: 2,
      passes: 2,
      hold: 10,
      budget: 4,
      idle: 300,
    },
  },
  events: [[now - 3, "Health", "lon-04", "Ready · HTTPS probe passed"]],
  exits: ids.map((id, i) => ({
    state: "Ready",
    worker: {
      id,
      city: ["Amsterdam", "Frankfurt", "Helsinki", "London"][i],
      country: ["nl", "de", "fi", "gb"][i],
      count: [342, 318, 309, 315][i],
      ms: [18, 24, 36, 28][i],
      checks: 2,
      managed: true,
      history: Array.from({ length: 60 }, (_, j) => [
        now - j * 60,
        !((i === 1 && j === 40) || (i === 2 && j === 11)),
      ]),
    },
  })),
  samples: Array.from({ length: 121 }, (_, j) => [
    now - j * 30,
    Math.round(
      1284 -
        5.3 * j -
        115 * Math.sin(j / 9) -
        55 * Math.sin(j / 2.5) -
        19 * Math.sin(j / 1.3),
    ),
  ]),
};
const browser = await chromium.launch(
  process.env.CI ? {} : { channel: "chrome" },
);
const p = await browser.newPage({
  viewport: { width: 1250, height: 922 },
  deviceScaleFactor: 1.5,
});
try {
  await p.route("**/*", async (r) => {
    const path = new URL(r.request().url()).pathname;
    if (path === "/api/status") return r.fulfill({ json: data });
    if (!["/", "/app.js", "/app.svg", "/app.css"].includes(path))
      return r.abort();
    return r.fulfill({
      path: "admin/dist" + (path === "/" ? "/index.html" : path),
    });
  });
  await p.goto("http://wirepivot.invalid/");
  await p.locator("input").fill("synthetic");
  await p.locator("button").click();
  await p.getByText("Gateway overview").waitFor();
  await p.evaluate(() => document.fonts.ready);
  assert.equal(await p.locator(".row.plain").count(), 4);
  await p.screenshot({ path: "site/public/console.png" });
} finally {
  await browser.close();
}
