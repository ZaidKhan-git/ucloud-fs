import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const outDir = resolve(process.cwd(), "website/out");
for (const page of ["index.html", "download.html", "docs.html", "changelog.html"]) {
  const full = resolve(outDir, page);
  assert.ok(existsSync(full), `Expected static export ${page} at ${full}`);
  const html = readFileSync(full, "utf8");
  assert.ok(html.includes("UcloudFS"), `Expected UcloudFS brand in ${page}`);
}

const syncedChangelog = resolve(process.cwd(), "website/src/data/CHANGELOG.md");
assert.ok(existsSync(syncedChangelog), "Expected synced CHANGELOG.md in website/src/data/");

console.log("Self-check passed: all static routes and synced changelog verified.");
