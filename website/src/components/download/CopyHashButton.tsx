"use client";

import { Check, Copy } from "lucide-react";
import { useState } from "react";

export function CopyHashButton({ sha256, filename }: { sha256: string | null; filename: string }) {
  const [copied, setCopied] = useState(false);

  if (!sha256) {
    return (
      <div className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-3 py-2 font-mono text-[11px] text-[var(--text-muted)]">
        SHA-256 available on GitHub Release page · Verify with{" "}
        <code className="text-[var(--text-secondary)]">Get-FileHash {filename}</code>
      </div>
    );
  }

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(sha256);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore clipboard errors
    }
  };

  return (
    <div className="flex min-w-0 items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-3 py-2 font-mono text-[11px] text-[var(--text-secondary)]">
      <span className="min-w-0 truncate" title={sha256}>
        SHA-256: {sha256.slice(0, 12)}...{sha256.slice(-8)} · Get-FileHash {filename}
      </span>
      <button
        type="button"
        onClick={copy}
        className="flex shrink-0 cursor-pointer items-center gap-1 rounded px-2 py-0.5 text-[11px] font-medium text-[var(--accent-primary)] hover:bg-[var(--tint-accent)]"
      >
        {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
        <span>{copied ? "Copied" : "Copy"}</span>
      </button>
    </div>
  );
}
