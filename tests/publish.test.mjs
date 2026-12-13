import { test } from "node:test";
import { readFile, mkdtemp, mkdir, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInstrumenter } from "istanbul-lib-instrument";
import coverage from "istanbul-lib-coverage";
import assert from "node:assert/strict";

// Execute the actual deployment entry point with a synthetic tree, token and network.
test("publisher validates files, retries transient failures and writes HTML last", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "wirepivot-site-"));
  const cwd = process.cwd();
  t.after(async () => {
    process.chdir(cwd);
    await rm(dir, { recursive: true, force: true });
  });
  const script = await readFile("scripts/publish.mjs", "utf8");
  const source = createInstrumenter({
    esModules: true,
    coverageGlobalScope: "globalThis",
    coverageGlobalScopeFunc: false,
  }).instrumentSync(script, "scripts/publish.mjs");
  const moduleUrl =
    "data:text/javascript;base64," + Buffer.from(source).toString("base64");
  let attempt = 0;
  const run = () => import(moduleUrl + "#" + ++attempt);
  process.chdir(dir);
  await mkdir("out/docs", { recursive: true });
  await writeFile("out/index.html", "hello");
  await writeFile("out/docs/test.css", "body{}");
  const requests = [];
  let fail = false;
  t.mock.method(globalThis, "fetch", async (url, options) => {
    requests.push({ url, options });
    if (fail || requests.length === 1) throw Error("offline");
    if (requests.length === 2) return new Response(null, { status: 503 });
    return new Response(null, { status: 201 });
  });
  t.mock.method(globalThis, "setTimeout", (fn) => queueMicrotask(fn));
  delete process.env.BUNNY_STORAGE_KEY;
  await assert.rejects(run, /Missing zone credential/);
  process.env.BUNNY_STORAGE_KEY = "synthetic";
  await run();
  assert.equal(requests.length, 4);
  for (const [i, { url, options }] of requests.entries()) {
    assert.equal(
      url,
      "https://storage.bunnycdn.com/wirepivot/" +
        (i === 3 ? "index.html" : "docs/test.css"),
    );
    assert.equal(options.method, "PUT");
    assert.equal(options.redirect, "error");
    assert.equal(options.headers.AccessKey, "synthetic");
    assert.equal(
      options.headers["Content-Type"],
      i === 3 ? "text/html" : "text/css",
    );
    assert.equal(String(options.body), i === 3 ? "hello" : "body{}");
  }
  fail = true;
  await assert.rejects(run, /Upload failed/);
  assert.equal(requests.length, 8);
  await rm("out/docs/test.css");
  await writeFile("out/unexpected.conf", "fixture");
  await assert.rejects(run, /Unexpected public asset/);
  assert.equal(requests.length, 8);
  const report = coverage
    .createCoverageMap(globalThis.__coverage__)
    .fileCoverageFor("scripts/publish.mjs")
    .toSummary();
  for (const metric of ["statements", "branches", "lines", "functions"]) {
    assert.equal(report[metric].covered, report[metric].total, metric);
  }
});
