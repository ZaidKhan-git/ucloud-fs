import { getChangelogEntries } from "@/lib/changelog";
import { REPO_URL } from "@/data/ucloud-spec";

export default function ChangelogPage() {
  const entries = getChangelogEntries();

  return (
    <div className="mx-auto max-w-4xl space-y-6 px-4 py-12 sm:px-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-3xl font-extrabold tracking-tight text-[var(--text-primary)]">
            Changelog
          </h1>
          <p className="mt-1 text-sm text-[var(--text-secondary)]">
            Parsed automatically at build time from repository{" "}
            <code className="font-mono text-xs">CHANGELOG.md</code>.
          </p>
        </div>
        <a
          href={`${REPO_URL}/releases`}
          target="_blank"
          rel="noreferrer"
          className="text-xs font-medium text-[var(--accent-primary)] underline"
        >
          GitHub Releases →
        </a>
      </div>

      <div className="space-y-4">
        {entries.map((entry) => (
          <article
            key={entry.version}
            className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-6"
          >
            <div className="flex items-center gap-3">
              <span className="font-mono text-lg font-bold text-[var(--accent-primary)]">
                {entry.version}
              </span>
              {entry.date && (
                <span className="text-xs text-[var(--text-muted)]">{entry.date}</span>
              )}
            </div>
            {entry.summary.length > 0 && (
              <ul className="mt-3 list-inside list-disc space-y-1 text-sm text-[var(--text-secondary)]">
                {entry.summary.map((line, idx) => (
                  <li key={idx}>{line}</li>
                ))}
              </ul>
            )}
          </article>
        ))}
      </div>
    </div>
  );
}
