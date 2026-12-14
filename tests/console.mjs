import { chromium } from "playwright";
import assert from "node:assert/strict";

const browser = await chromium.launch(
  process.env.CI ? {} : { channel: "chrome" },
);
const page = await browser.newPage({ viewport: { width: 1360, height: 940 } });
page.setDefaultTimeout(5000);
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
const button = (name) => page.getByRole("button", { name, exact: true });
const click = (name) => button(name).click();
const visible = (text) =>
  page.getByText(text, { exact: false }).first().waitFor();
const base = "http://127.0.0.1:" + process.argv[2];
try {
  await page.goto(base);
  await page.locator("input").fill("bad");
  await click("Sign in");
  await visible("Invalid token");
  await page.locator("input").fill("sample-local-admin-token-for-testing-only");
  await click("Sign in");
  await visible("Gateway overview");
  await click("Edit client endpoint");
  await visible("The listener accepts only local connections");
  await page.getByLabel("Client address").fill("proxy.example.org:3128");
  await click("Save endpoint");
  await visible("proxy.example.org:3128");
  await click("Edit client endpoint");
  await click("Use automatic");
  await click("Save endpoint");
  await visible("Client endpoint updated");
  await click("15m");
  await click("24h");
  await click("1h");
  await page.locator(".trace").hover();
  await click("Check all exits");
  await visible("Probe requested");
  await click("Manage exits");
  await click("Check now");
  await visible("Probe requested");
  await click("Drain exit");
  await click("Resume");
  await visible("resumed");
  await click("Pools");
  await page.locator(".choices > button").nth(1).click();
  await page.getByRole("switch", { name: "Rotate on a schedule" }).click();
  const span = (name) => page.getByLabel(name, { exact: true });
  await span("Shortest").fill("2h");
  await span("Longest").fill("1h");
  await visible("shortest time exceeds");
  await span("Shortest").fill("10m");
  const tab = (name) =>
    page.locator(".pool-tabs button", { hasText: name }).click();
  await tab("Warm pool");
  await page.getByLabel("Max warm exits").fill("2");
  await tab("Exits");
  await click("Move b up");
  await click("Move b down");
  await click("Configuration");
  await click("Health & limits");
  await page.locator("input").nth(1).fill("3");
  await visible("probe timeout must be shorter");
  await page.locator("input").nth(1).fill("1");
  await click("Review changes");
  await visible("Validation passed");
  await click("Apply revision 2");
  await visible("Revision 2 applied");
  await click("Review rollback");
  await click("Apply revision 3");
  await visible("Revision 3 applied");
  await click("Activity");
  await click("Routing");
  await visible("Resumed");
  await page.setViewportSize({ width: 390, height: 844 });
  for (const name of [
    "Exits",
    "Pools",
    "Rules",
    "Clients",
    "Configuration",
    "Overview",
  ]) {
    await page.locator("nav").getByText(name).click();
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth),
      390,
    );
  }
  await click("Sign out");
  await visible("Admin token");
  assert.deepEqual(errors, []);
  console.log("admin sign-in, probes, drain, apply and rollback passed");
} finally {
  await browser.close();
}
