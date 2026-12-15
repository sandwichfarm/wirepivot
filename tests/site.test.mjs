import { test } from "node:test";
import { chromium } from "playwright";
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { extname } from "node:path";
import assert from "node:assert/strict";
test("landing page and operator guide", async (t) => {
  const server = createServer(async (req, res) => {
    const pathname = new URL(req.url, "http://localhost").pathname;
    const file =
      "out" + pathname + (pathname.endsWith("/") ? "index.html" : "");
    try {
      const bytes = await readFile(file);
      res.setHeader(
        "content-type",
        {
          ".css": "text/css",
          ".html": "text/html",
          ".js": "text/javascript",
          ".png": "image/png",
          ".svg": "image/svg+xml",
          ".json": "application/json",
          ".woff2": "font/woff2",
        }[extname(file)] || "application/octet-stream",
      );
      res.end(bytes);
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const url = "http://127.0.0.1:" + server.address().port;
  const browser = await chromium.launch(
    process.env.CI ? {} : { channel: "chrome" },
  );
  t.after(() => browser.close());
  const p = await browser.newPage();
  const errors = [];
  p.on("response", (r) => {
    if (r.status() >= 400) errors.push(r.url());
  });
  p.on("pageerror", (e) => errors.push(String(e)));
  for (const [width, height] of [
    [1440, 900],
    [1280, 720],
    [390, 844],
    [320, 640],
  ]) {
    await p.setViewportSize({ width, height });
    await p.goto(url, { waitUntil: "networkidle" });
    assert.equal(
      await p.evaluate(() => document.documentElement.scrollWidth),
      width,
    );
    const screenshot = p.locator("figure img");
    assert.ok((await screenshot.boundingBox()).y < height);
    assert.ok(await screenshot.evaluate((el) => el.naturalWidth > 1000));
    assert.equal(
      await p.locator("nav a").last().getAttribute("href"),
      "https://github.com/sandwichfarm/wirepivot",
    );
    if (process.env.CAPTURE)
      await p.screenshot({ path: "/tmp/wpsite" + width + ".png" });
    await screenshot.click();
    await p.locator("#console").click();
  }
  for (const path of [
    "",
    "start",
    "routing",
    "admin",
    "config",
    "docker",
    "tunpivot",
    "networks",
    "security",
  ]) {
    const response = await p.goto(
      url + "/docs/" + (path ? path + ".html" : ""),
      { waitUntil: "networkidle" },
    );
    assert.equal(response.status(), 200);
    await p.locator("h1").first().waitFor();
    const links = await p
      .locator("a[href]")
      .evaluateAll((nodes) =>
        nodes.map((n) => n.href).filter((h) => h.startsWith(location.origin)),
      );
    for (const target of new Set(links.map((h) => h.split("#")[0])))
      assert.equal((await p.request.get(target)).status(), 200, target);
  }
  assert.deepEqual(errors, []);
});
