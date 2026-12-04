import Link from "next/link";
import { REPO_URL } from "@/data/ucloud-spec";

export function Footer() {
  return (
    <footer className="border-t border-[var(--border-subtle)] bg-[var(--bg-panel)]">
      <div className="mx-auto flex max-w-6xl flex-col gap-4 px-4 py-6 sm:flex-row sm:items-center sm:justify-between sm:px-6">
        <div className="flex flex-col gap-1">
          <div className="flex items-center gap-2 text-xs font-semibold text-[var(--text-primary)]">
            {/* eslint-disable-next-line @next/next/no-img-element */}
            <img src="/assets/logo-mark.svg" alt="" width={32} height={32} className="h-8 w-8" />
            <span>UcloudFS</span>
            <span className="font-mono font-normal text-[var(--text-muted)]">· MIT Open-Source</span>
          </div>
          <p className="font-mono text-[11px] text-[var(--text-muted)]">
            Windows 10 / 11 (x64) · WinFsp v2.0+ · Static MSVC · DPAPI &amp; Argon2id
          </p>
        </div>

        <nav className="flex flex-wrap items-center gap-5 text-xs font-medium text-[var(--text-secondary)]">
          <Link href="/" className="transition-colors hover:text-[var(--text-primary)]">
            Home
          </Link>
          <Link href="/download" className="transition-colors hover:text-[var(--text-primary)]">
            Download
          </Link>
          <Link href="/docs" className="transition-colors hover:text-[var(--text-primary)]">
            Docs
          </Link>
          <Link href="/changelog" className="transition-colors hover:text-[var(--text-primary)]">
            Changelog
          </Link>
          <a
            href={REPO_URL}
            target="_blank"
            rel="noreferrer"
            className="transition-colors hover:text-[var(--text-primary)]"
          >
            GitHub
          </a>
          <a
            href={`${REPO_URL}/discussions`}
            target="_blank"
            rel="noreferrer"
            className="transition-colors hover:text-[var(--text-primary)]"
          >
            Discussions
          </a>
        </nav>
      </div>
    </footer>
  );
}
