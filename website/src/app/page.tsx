import Link from "next/link";
import { getChangelogEntries } from "@/lib/changelog";
import { getLatestRelease } from "@/lib/github";
import { REPO_URL } from "@/data/ucloud-spec";
import { ShatterDownloadButton } from "@/components/shatter/ShatterDownloadButton";
import { CommandDeckPreview } from "@/components/home/CommandDeckPreview";
import { RoutingVisualizer } from "@/components/home/RoutingVisualizer";

export default async function HomePage() {
  const [release, changelog] = await Promise.all([
    getLatestRelease(),
    Promise.resolve(getChangelogEntries().slice(0, 3)),
  ]);

  return (
    <div className="pb-20">
      {/* Subtle Top Release Strip */}
      <div className="border-b border-[var(--border-subtle)] bg-[var(--bg-panel)] px-4 py-2 text-center font-mono text-xs text-[var(--text-secondary)]">
        <span className="text-[var(--accent-primary)]">{release.tagName}</span>
        {" · "}Windows 10 / 11 (x64){" · "}MIT Open Source
      </div>

      <div className="mx-auto max-w-6xl space-y-14 px-4 pt-8 sm:space-y-24 sm:px-6 sm:pt-20">
        {/* 1. Left-Aligned Editorial Hero + Framed Product Stage */}
        <section className="space-y-8 sm:space-y-10">
          <div className="max-w-2xl space-y-4 sm:space-y-5">
            <h1 className="text-3xl font-medium tracking-tight text-[var(--text-primary)] sm:text-5xl sm:leading-[1.12]">
              Built to unify every cloud into one native{" "}
              <span className="font-serif italic text-[var(--accent-primary)]">X:\</span> drive.
            </h1>
            <p className="text-base leading-relaxed text-[var(--text-secondary)] sm:text-lg">
              Pool Google Drive, OneDrive, Dropbox, and S3-compatible buckets behind WinFsp—with a
              Tauri 2 Command Deck, zero local disk cache, and a 150 MB RAM ceiling.
            </p>

            <div className="flex flex-col gap-2.5 pt-1 sm:flex-row sm:flex-wrap sm:items-center sm:gap-3">
              <ShatterDownloadButton className="w-full cursor-pointer rounded-full bg-[var(--accent-primary)] px-6 py-3 text-center text-sm font-semibold text-white transition-opacity hover:opacity-90 sm:w-auto sm:py-2.5">
                Download for Windows
              </ShatterDownloadButton>

              <div className="flex flex-wrap items-center gap-2.5 sm:gap-3">
                <Link
                  href="/docs"
                  className="flex-1 rounded-full border border-[var(--border-subtle)] bg-[var(--bg-card)] px-4 py-2.5 text-center text-sm font-medium text-[var(--text-primary)] transition-colors hover:border-[var(--border-strong)] sm:flex-none sm:px-5"
                >
                  Quick Start &amp; Docs →
                </Link>

                <a
                  href={REPO_URL}
                  target="_blank"
                  rel="noreferrer"
                  className="flex-1 rounded-full border border-[var(--border-subtle)] bg-[var(--bg-card)] px-4 py-2.5 text-center text-sm font-medium text-[var(--text-secondary)] transition-colors hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] sm:flex-none"
                >
                  ★ Star on GitHub{release.starsCount > 0 ? ` (${release.starsCount})` : ""}
                </a>
              </div>
            </div>
          </div>

          {/* Wide Framed Command Deck / CLI Stage over Azure Mono Glow */}
          <div
            className="rounded-2xl border border-[var(--border-subtle)] p-3 sm:p-6"
            style={{
              background:
                "radial-gradient(ellipse 80% 60% at 50% 0%, var(--tint-accent), var(--bg-panel) 75%)",
            }}
          >
            <CommandDeckPreview />
          </div>
        </section>

        {/* 2. Alternating Narrative Section A: Routing & Striping */}
        <section className="grid grid-cols-1 items-start gap-8 lg:grid-cols-[320px_minmax(0,1fr)] lg:gap-10">
          <div className="min-w-0 space-y-3">
            <p className="font-mono text-xs font-medium text-[var(--accent-primary)]">
              PLACEMENT ENGINE
            </p>
            <h2 className="text-2xl font-medium tracking-tight text-[var(--text-primary)] sm:text-3xl">
              Route every upload by policy, not guesswork.
            </h2>
            <p className="text-sm leading-relaxed text-[var(--text-secondary)]">
              Choose Most Free, Round-Robin, or Custom Priority. Enable opt-in 20 MiB cross-account
              striping to store files larger than any single cloud quota.
            </p>
            <Link
              href="/docs#providers"
              className="inline-block pt-1 text-sm font-medium text-[var(--accent-primary)] hover:underline"
            >
              Explore provider matrix →
            </Link>
          </div>

          <div className="min-w-0 rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-4 sm:p-6">
            <RoutingVisualizer />
          </div>
        </section>

        {/* 3. Alternating Narrative Section B: Zero Disk Cache & Vaults */}
        <section className="grid grid-cols-1 items-center gap-8 lg:grid-cols-[minmax(0,1fr)_340px] lg:gap-10">
          <div className="order-2 min-w-0 rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-4 sm:p-6 lg:order-1">
            <div className="space-y-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-5 font-mono text-xs">
              <div className="flex items-center justify-between border-b border-[var(--border-subtle)] pb-2.5 text-[var(--text-muted)]">
                <span>ucloud-fs · runtime telemetry</span>
                <span className="text-[var(--status-success)]">● zero disk cache</span>
              </div>
              <p className="text-[var(--text-secondary)]">
                SharedBlockCache: <span className="text-[var(--text-primary)]">512 KB range blocks + paced readahead</span>
              </p>
              <p className="text-[var(--text-secondary)]">
                MemoryBackpressureValve: <span className="text-[var(--accent-primary)]">150 MB RAM ceiling</span>
              </p>
              <p className="text-[var(--text-secondary)]">
                Desktop Vault: <span className="text-[var(--text-primary)]">Windows DPAPI (vault.enc)</span>
              </p>
              <p className="text-[var(--text-secondary)]">
                CLI Vault: <span className="text-[var(--text-primary)]">Argon2id + ChaCha20-Poly1305 (ZeroizeOnDrop)</span>
              </p>
            </div>
          </div>

          <div className="order-1 min-w-0 space-y-3 lg:order-2">
            <p className="font-mono text-xs font-medium text-[var(--accent-primary)]">
              STREAMING &amp; SECURITY
            </p>
            <h2 className="text-2xl font-medium tracking-tight text-[var(--text-primary)] sm:text-3xl">
              Zero persistent disk cache. Encrypted at rest.
            </h2>
            <p className="text-sm leading-relaxed text-[var(--text-secondary)]">
              Reads and writes stream through bounded RAM buffers with no local file leftovers.
              Credentials stay encrypted via Windows DPAPI or Argon2id passphrase vaults.
            </p>
            <Link
              href="/docs#architecture"
              className="inline-block pt-1 text-sm font-medium text-[var(--accent-primary)] hover:underline"
            >
              Read architecture details →
            </Link>
          </div>
        </section>

        {/* 4. 3-Column Changelog Strip */}
        <section className="space-y-5">
          <div className="flex items-center justify-between">
            <h2 className="text-xl font-medium tracking-tight text-[var(--text-primary)]">
              Changelog
            </h2>
            <Link
              href="/changelog"
              className="text-sm font-medium text-[var(--accent-primary)] hover:underline"
            >
              All releases →
            </Link>
          </div>

          <div className="grid grid-cols-1 gap-4 md:grid-cols-3">
            {changelog.map((entry) => (
              <Link
                key={entry.version}
                href="/changelog"
                className="group flex flex-col justify-between rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-5 transition-colors hover:border-[var(--border-strong)]"
              >
                <div className="space-y-2">
                  <div className="flex items-center justify-between font-mono text-xs">
                    <span className="font-bold text-[var(--accent-primary)]">{entry.version}</span>
                    {entry.date && <span className="text-[var(--text-muted)]">{entry.date}</span>}
                  </div>
                  <p className="line-clamp-3 text-xs leading-relaxed text-[var(--text-secondary)]">
                    {entry.summary[0] ?? "Release updates and improvements."}
                  </p>
                </div>
                <span className="mt-4 text-xs font-medium text-[var(--text-muted)] group-hover:text-[var(--text-primary)]">
                  Read notes →
                </span>
              </Link>
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}
