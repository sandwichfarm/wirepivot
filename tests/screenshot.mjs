import { chromium } from "playwright";
import assert from "node:assert/strict";
import { data } from "./fixture.mjs";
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
