import { readFile, readdir } from "node:fs/promises";
import { extname } from "node:path";

const mime = {
  ".woff": "font/woff",
  ".js": "text/javascript",
  ".css": "text/css",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".json": "application/json",
  ".html": "text/html",
};
const files = (await readdir("out", { recursive: true, withFileTypes: true }))
  .filter((d) => d.isFile())
  .map((d) => d.parentPath + "/" + d.name);
const base = "https://storage.bunnycdn.com/wirepivot/";
if (!process.env.BUNNY_STORAGE_KEY) throw Error("Missing zone credential");
async function upload(file) {
  const type = mime[extname(file)];
  if (!type || !file.startsWith("out/"))
    throw Error("Unexpected public asset " + file);
  const body = await readFile(file);
  for (let attempt = 0; attempt < 4; attempt++) {
    const result = await fetch(base + file.slice(4), {
      method: "PUT",
      redirect: "error",
      headers: {
        AccessKey: process.env.BUNNY_STORAGE_KEY,
        "Content-Type": type,
      },
      body,
      signal: AbortSignal.timeout(60000),
    }).catch(() => null);
    if (result?.ok) {
      await result.arrayBuffer();
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 1000 * 2 ** attempt));
  }
  throw Error("Upload failed for " + file);
}
for (const html of [false, true]) {
  const group = files.filter((f) => f.endsWith(".html") === html);
  for (let i = 0; i < group.length; i += 6)
    await Promise.all(group.slice(i, i + 6).map(upload));
}
console.log("Uploaded", files.length, "public assets");
