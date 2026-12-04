"use client";

import { useState } from "react";
import { PROVIDERS, ROUTING_POLICIES, type RoutingPolicyId } from "@/data/ucloud-spec";

export function RoutingVisualizer() {
  const [selected, setSelected] = useState<RoutingPolicyId>("most-free");
  const [striping, setStriping] = useState(false);

  const fileSizeGb = striping ? 24 : 3.2;
  const targetProvider =
    selected === "most-free"
      ? "Cloudflare R2 (115.3 GB free)"
      : selected === "round-robin"
        ? "OneDrive → Dropbox → Google Drive → R2"
        : "Custom Priority #1 (Google Drive)";

  return (
    <section className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-xl font-bold tracking-tight text-[var(--text-primary)] sm:text-2xl">
          Upload Routing Policy &amp; 20 MiB Striping Simulator
        </h2>
        <label className="flex cursor-pointer items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-card)] px-3 py-1.5 text-xs font-medium text-[var(--text-primary)]">
          <input
            type="checkbox"
            checked={striping}
            onChange={(e) => setStriping(e.target.checked)}
            className="accent-[var(--accent-primary)]"
          />
          <span>Simulate 24 GB file (--auto-chunk 20 MiB striping)</span>
        </label>
      </div>

      <div className="grid gap-4 md:grid-cols-3">
        {ROUTING_POLICIES.map((policy) => {
          const active = selected === policy.id;
          return (
            <button
              key={policy.id}
              type="button"
              onClick={() => setSelected(policy.id)}
              className={`cursor-pointer rounded-xl border p-4 text-left transition-colors ${
                active
                  ? "border-[var(--accent-primary)] bg-[var(--tint-accent)]"
                  : "border-[var(--border-subtle)] bg-[var(--bg-card)] hover:border-[var(--border-strong)]"
              }`}
            >
              <p
                className={`text-sm font-semibold ${
                  active ? "text-[var(--accent-primary)]" : "text-[var(--text-primary)]"
                }`}
              >
                {policy.label}
              </p>
              <p className="mt-1.5 text-xs leading-relaxed text-[var(--text-secondary)]">
                {policy.summary}
              </p>
            </button>
          );
        })}
      </div>

      <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-panel)] px-4 py-3 font-mono text-xs">
        <span className="text-[var(--text-secondary)]">
          Simulated upload ({fileSizeGb} GB):{" "}
          <strong className="text-[var(--text-primary)]">
            {striping
              ? `Split into ${Math.ceil((fileSizeGb * 1024) / 20)} × 20 MiB chunks (*.ucloud_manifest.json) across ${PROVIDERS.length} accounts`
              : `Routed to ${targetProvider}`}
          </strong>
        </span>
        <span className="text-[var(--status-success)]">EphemeralWriteHandle · 0 disk cache</span>
      </div>
    </section>
  );
}
