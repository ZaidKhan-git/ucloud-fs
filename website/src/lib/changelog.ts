import { readFileSync, existsSync } from "node:fs";
import { resolve } from "node:path";

export interface ChangelogEntry {
  version: string;
  date: string | null;
  summary: string[];
}

export function parseChangelogMarkdown(raw: string): ChangelogEntry[] {
  const entries: ChangelogEntry[] = [];
  let current: ChangelogEntry | null = null;

  for (const line of raw.split(/\r?\n/)) {
    const h2 = line.match(/^##\s+\[?([^\]\s]+)\]?(?:\s*-\s*(.+))?$/);
    if (h2) {
      if (current) entries.push(current);
      current = {
        version: h2[1],
        date: h2[2]?.trim() ?? null,
        summary: [],
      };
      continue;
    }
    if (!current) continue;
    const bullet = line.match(/^[-*]\s+(.+)$/);
    if (bullet && current.summary.length < 8) {
      current.summary.push(bullet[1].replace(/\*\*/g, "").trim());
    }
  }
  if (current) entries.push(current);
  return entries;
}

export function getChangelogEntries(): ChangelogEntry[] {
  const localPath = resolve(process.cwd(), "src/data/CHANGELOG.md");
  const rootPath = resolve(process.cwd(), "../CHANGELOG.md");
  const target = existsSync(localPath) ? localPath : existsSync(rootPath) ? rootPath : null;
  if (!target) {
    return [
      {
        version: "v3.1.0",
        date: "2026-12-06",
        summary: [
          "Deferred single-shot uploads, 3-stage MutationCoalescer with native batch deletes, split Read/Write AIMD limiter, and non-blocking cancellable mount.",
        ],
      },
    ];
  }
  return parseChangelogMarkdown(readFileSync(target, "utf8"));
}
