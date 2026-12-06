import { formatBytes, getLatestRelease } from "@/lib/github";
import { REPO_URL } from "@/data/ucloud-spec";
import { CopyHashButton } from "@/components/download/CopyHashButton";
import { DownloadButton } from "@/components/download/DownloadButton";
import { PrereqChecklist } from "@/components/download/PrereqChecklist";
import { FeedbackRatingForm } from "@/components/download/FeedbackRatingForm";
import { GiscusComments } from "@/components/download/GiscusComments";

export default async function DownloadPage() {
  const release = await getLatestRelease();
  const formattedDate = release.publishedAt
    ? new Date(release.publishedAt).toLocaleDateString("en-US", {
        year: "numeric",
        month: "short",
        day: "numeric",
      })
    : "Latest Release";

  return (
    <div className="mx-auto max-w-6xl space-y-6 px-4 py-8 sm:space-y-8 sm:px-6 sm:py-12">
      {/* Header + GitHub Star CTA */}
      <div className="flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <div className="flex flex-wrap items-center gap-3">
            <h1 className="text-3xl font-extrabold tracking-tight text-[var(--text-primary)] sm:text-4xl">
              Download UcloudFS
            </h1>
            <span className="rounded-full border border-[var(--accent-primary)]/40 bg-[var(--tint-accent)] px-3 py-1 font-mono text-xs font-bold text-[var(--accent-primary)]">
              {release.tagName}
            </span>
          </div>
          <p className="mt-1.5 text-sm text-[var(--text-secondary)]">
            Version <span className="font-mono font-semibold text-[var(--text-primary)]">{release.tagName}</span> ·{" "}
            {formattedDate} · Windows 10 / 11 (x64)
          </p>
        </div>

        <a
          href={REPO_URL}
          target="_blank"
          rel="noreferrer"
          className="w-full rounded-xl bg-[#238636] px-5 py-3 text-center text-sm font-semibold text-white transition-colors hover:bg-[#2ea043] sm:w-auto"
        >
          ★ Star us on GitHub
          {release.starsCount > 0 ? ` (${release.starsCount})` : ""}
        </a>
      </div>

      {/* 2-Column Latest GUI & CLI Binary Cards */}
      <div className="grid grid-cols-1 gap-5 md:grid-cols-2">
        {/* Desktop GUI */}
        <div className="flex min-w-0 flex-col justify-between gap-4 rounded-xl border border-[var(--accent-primary)] bg-[var(--bg-card)] p-5 sm:p-6">
          <div>
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-lg font-bold text-[var(--text-primary)]">
                Desktop GUI (Command Deck)
              </h2>
              <span className="rounded-md bg-[var(--tint-accent)] px-2 py-0.5 font-mono text-xs font-semibold text-[var(--accent-primary)]">
                {release.tagName}
              </span>
            </div>
            <p className="mt-1.5 text-sm text-[var(--text-secondary)]">
              Tauri 2 frameless Command Deck, System Tray Flyout, and 3-step Setup Wizard.
              Statically linked MSVC binary (no VC++ Redistributable required).
            </p>
          </div>

          <div className="space-y-2.5">
            <DownloadButton
              label={`Download ${release.desktopGui.name}`}
              sizeLabel={formatBytes(release.desktopGui.size)}
              href={release.desktopGui.downloadUrl}
              filename={release.desktopGui.name}
              variant="primary"
            />
            <CopyHashButton sha256={release.desktopGui.sha256} filename={release.desktopGui.name} />
          </div>
        </div>

        {/* CLI */}
        <div className="flex min-w-0 flex-col justify-between gap-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-5 sm:p-6">
          <div>
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-lg font-bold text-[var(--text-primary)]">
                Command-Line Interface (CLI)
              </h2>
              <span className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-panel)] px-2 py-0.5 font-mono text-xs font-semibold text-[var(--text-secondary)]">
                {release.tagName}
              </span>
            </div>
            <p className="mt-1.5 text-sm text-[var(--text-secondary)]">
              Headless virtual drive mounting, OAuth login, Argon2id + ChaCha20-Poly1305 passphrase
              vault, and <code className="font-mono text-xs">--auto-chunk</code> striping.
            </p>
          </div>

          <div className="space-y-2.5">
            <DownloadButton
              label={`Download ${release.cli.name}`}
              sizeLabel={formatBytes(release.cli.size)}
              href={release.cli.downloadUrl}
              filename={release.cli.name}
              variant="secondary"
            />
            <CopyHashButton sha256={release.cli.sha256} filename={release.cli.name} />
          </div>
        </div>
      </div>

      {/* Release Notes */}
      {release.body && (
        <section className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-5">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-bold text-[var(--text-primary)]">
              Release Notes ({release.tagName})
            </h2>
            <a
              href={release.releasePageUrl}
              target="_blank"
              rel="noreferrer"
              className="text-xs text-[var(--accent-primary)] underline"
            >
              View on GitHub →
            </a>
          </div>
          <pre className="mt-3 max-h-48 overflow-y-auto whitespace-pre-wrap font-mono text-xs leading-relaxed text-[var(--text-secondary)]">
            {release.body}
          </pre>
        </section>
      )}

      {/* Prerequisites & SmartScreen */}
      <PrereqChecklist />

      {/* Feedback Rating + Giscus Community Q&A */}
      <div className="grid grid-cols-1 gap-6 lg:grid-cols-2">
        <FeedbackRatingForm />
        <GiscusComments />
      </div>
    </div>
  );
}
