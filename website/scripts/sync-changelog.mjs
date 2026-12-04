import { copyFileSync, existsSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const rootChangelog = resolve(here, "../../CHANGELOG.md");
const dest = resolve(here, "../src/data/CHANGELOG.md");

if (existsSync(rootChangelog)) {
  mkdirSync(dirname(dest), { recursive: true });
  copyFileSync(rootChangelog, dest);
  console.log("Synced CHANGELOG.md -> website/src/data/CHANGELOG.md");
} else if (!existsSync(dest)) {
  console.warn("Root CHANGELOG.md not found; ensure website/src/data/CHANGELOG.md exists.");
}
