"use client";

import { Check, Copy } from "lucide-react";
import { useState } from "react";
import { CLI_COMMANDS } from "@/data/ucloud-spec";

export function CliBuilder() {
  const [cmdId, setCmdId] = useState(CLI_COMMANDS[0].id);
  const [provider, setProvider] = useState("google");
  const [drive, setDrive] = useState("X:");
  const [autoChunk, setAutoChunk] = useState(true);
  const [passphrase, setPassphrase] = useState(false);
  const [copied, setCopied] = useState(false);

  const active = CLI_COMMANDS.find((c) => c.id === cmdId) ?? CLI_COMMANDS[0];
  const output = active.build({ provider, drive, autoChunk, passphrase });

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(output);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore clipboard errors
    }
  };

  return (
    <section id="cli-builder" className="space-y-4 rounded-xl border border-[var(--accent-primary)]/50 bg-[var(--bg-card)] p-6">
      <div>
        <h2 className="text-lg font-bold text-[var(--text-primary)]">
          Live CLI Command Builder (ucloud-fs.exe)
        </h2>
        <p className="mt-1 text-xs text-[var(--text-secondary)]">{active.description}</p>
      </div>

      <div className="flex flex-wrap gap-2">
        {CLI_COMMANDS.map((c) => (
          <button
            key={c.id}
            type="button"
            onClick={() => setCmdId(c.id)}
            className={`cursor-pointer rounded-md border px-3 py-1.5 font-mono text-xs transition-colors ${
              cmdId === c.id
                ? "border-[var(--accent-primary)] bg-[var(--tint-accent)] text-[var(--accent-primary)]"
                : "border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            }`}
          >
            {c.label}
          </button>
        ))}
      </div>

      <div className="flex flex-wrap items-center gap-4 text-xs text-[var(--text-secondary)]">
        {active.needsProvider && (
          <label className="flex items-center gap-2">
            <span>Provider:</span>
            <select
              value={provider}
              onChange={(e) => setProvider(e.target.value)}
              className="rounded border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-2 py-1 font-mono text-[var(--text-primary)]"
            >
              <option value="google">google</option>
              <option value="onedrive">onedrive</option>
              <option value="dropbox">dropbox</option>
              <option value="s3">s3</option>
            </select>
          </label>
        )}

        {active.needsDrive && (
          <label className="flex items-center gap-2">
            <span>Drive:</span>
            <select
              value={drive}
              onChange={(e) => setDrive(e.target.value)}
              className="rounded border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-2 py-1 font-mono text-[var(--text-primary)]"
            >
              <option value="X:">X:</option>
              <option value="Z:">Z:</option>
              <option value="*">* (auto)</option>
            </select>
          </label>
        )}

        {active.supportsAutoChunk && (
          <label className="flex cursor-pointer items-center gap-1.5">
            <input
              type="checkbox"
              checked={autoChunk}
              onChange={(e) => setAutoChunk(e.target.checked)}
              className="accent-[var(--accent-primary)]"
            />
            <span className="font-mono">--auto-chunk (20 MiB striping)</span>
          </label>
        )}

        {active.id !== "set-credentials" && (
          <label className="flex cursor-pointer items-center gap-1.5">
            <input
              type="checkbox"
              checked={passphrase}
              onChange={(e) => setPassphrase(e.target.checked)}
              className="accent-[var(--accent-primary)]"
            />
            <span className="font-mono">UCLOUD_PASSPHRASE (Argon2id)</span>
          </label>
        )}
      </div>

      <div className="relative rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-shell)] p-4">
        <pre className="overflow-x-auto pr-16 font-mono text-xs leading-relaxed text-[var(--text-primary)]">
          {output}
        </pre>
        <button
          type="button"
          onClick={copy}
          className="absolute top-3 right-3 flex cursor-pointer items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2.5 py-1 text-[11px] font-medium text-[var(--accent-primary)]"
        >
          {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </button>
      </div>
    </section>
  );
}
