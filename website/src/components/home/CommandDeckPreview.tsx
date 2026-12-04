"use client";

import { useState } from "react";
import { PROVIDERS } from "@/data/ucloud-spec";

type PreviewTab = "Drive" | "Accounts" | "Activity" | "Settings" | "CLI";
const TABS: PreviewTab[] = ["Drive", "Accounts", "Activity", "Settings", "CLI"];

export function CommandDeckPreview() {
  const [tab, setTab] = useState<PreviewTab>("Drive");
  const totalFree = PROVIDERS.reduce((sum, p) => sum + p.sampleFreeGb, 0);
  const totalCap = PROVIDERS.reduce((sum, p) => sum + p.sampleTotalGb, 0);

  return (
    <div className="overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-panel)] shadow-2xl">
      {/* Window Titlebar */}
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-shell)] px-4 py-3">
        <div className="flex items-center gap-2.5">
          {/* eslint-disable-next-line @next/next/no-img-element */}
          <img src="/assets/logo-mark.svg" alt="" width={30} height={30} className="h-[30px] w-[30px]" />
          <span className="text-xs font-semibold text-[var(--text-primary)]">UcloudFS Command Deck</span>
        </div>

        <div className="flex flex-wrap items-center gap-1">
          {TABS.map((t) => (
            <button
              key={t}
              type="button"
              onClick={() => setTab(t)}
              className={`cursor-pointer rounded-md px-3 py-1 text-xs font-medium transition-colors ${
                tab === t
                  ? "bg-[var(--bg-elevated)] font-semibold text-[var(--text-primary)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              {t}
            </button>
          ))}
        </div>

        <span className="rounded-full bg-[var(--tint-success)] px-2.5 py-1 font-mono text-[11px] font-medium text-[var(--status-success)]">
          ● Mounted X:\ (CloudPool)
        </span>
      </div>

      {/* Tab Body */}
      <div className="p-5 sm:p-6">
        {tab === "Drive" && (
          <div className="space-y-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-sm font-semibold text-[var(--text-primary)]">
                Unified Pool Capacity — {totalFree.toFixed(1)} GB / {totalCap.toFixed(1)} GB Free
              </p>
              <span className="font-mono text-xs font-medium text-[#03DAC6]">
                RAM Buffer: 18.4 MB / 150.0 MB
              </span>
            </div>

            <div className="flex h-3.5 w-full gap-0.5 overflow-hidden rounded-md bg-[var(--bg-elevated)]">
              {PROVIDERS.map((p) => (
                <div
                  key={p.id}
                  style={{ width: `${(p.sampleTotalGb / totalCap) * 100}%`, backgroundColor: p.color }}
                  title={`${p.name}: ${p.sampleFreeGb} GB free`}
                />
              ))}
            </div>

            <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
              {PROVIDERS.map((p) => (
                <div
                  key={p.id}
                  className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-card)] p-3.5"
                >
                  <div className="mb-1.5 flex items-center gap-2">
                    <span className="h-2 w-2 rounded-full" style={{ backgroundColor: p.color }} />
                    {/* eslint-disable-next-line @next/next/no-img-element */}
                    <img src={p.icon} alt="" width={14} height={14} className="h-3.5 w-3.5" />
                    <span className="text-xs font-semibold text-[var(--text-primary)]">{p.name}</span>
                  </div>
                  <p className="font-mono text-[11px] text-[var(--text-secondary)]">
                    {p.sampleFreeGb} / {p.sampleTotalGb} GB Free
                  </p>
                  <p className="mt-1 text-[11px] font-medium text-[var(--status-success)]">● Healthy</p>
                </div>
              ))}
            </div>
          </div>
        )}

        {tab === "Accounts" && (
          <div className="grid gap-3 sm:grid-cols-2">
            {PROVIDERS.map((p) => (
              <div
                key={p.id}
                className="flex items-center justify-between rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-card)] px-4 py-3"
              >
                <div className="flex items-center gap-3">
                  {/* eslint-disable-next-line @next/next/no-img-element */}
                  <img src={p.icon} alt="" width={20} height={20} className="h-5 w-5" />
                  <div>
                    <p className="text-xs font-semibold text-[var(--text-primary)]">{p.name}</p>
                    <p className="font-mono text-[11px] text-[var(--text-muted)]">{p.auth}</p>
                  </div>
                </div>
                <span className="rounded bg-[var(--tint-success)] px-2 py-0.5 font-mono text-[10px] font-medium text-[var(--status-success)]">
                  Connected
                </span>
              </div>
            ))}
          </div>
        )}

        {tab === "Activity" && (
          <div className="space-y-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-card)] p-4 font-mono text-xs">
            <p className="text-[var(--status-success)]">[MOUNT] Mounted CloudPool at X:\ via WinFsp</p>
            <p className="text-[var(--text-secondary)]">[SYNC] DeltaSyncEngine reconciled 4 providers in 312 ms</p>
            <p className="text-[var(--text-secondary)]">[READ] Accessed X:\Media\demo.mp4 (SharedBlockCache 512 KB)</p>
            <p className="text-[var(--text-muted)]">[MEM] MemoryBackpressureValve: 18.4 MB / 150.0 MB ceiling</p>
          </div>
        )}

        {tab === "Settings" && (
          <div className="grid gap-3 sm:grid-cols-3">
            {[
              ["Drive Letter & Label", "X:\\ (CloudPool)"],
              ["Upload Routing Policy", "Most Free (Default)"],
              ["Cross-Account Striping", "20 MiB Chunks (Opt-In)"],
              ["Credential Vault", "Windows DPAPI (vault.enc)"],
              ["High Security Mode", "10-Hour Auto-Lock"],
              ["Auto-Open Explorer", "Enabled on Mount"],
            ].map(([k, v]) => (
              <div key={k} className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-card)] p-3">
                <p className="text-[11px] text-[var(--text-muted)]">{k}</p>
                <p className="mt-0.5 font-mono text-xs font-semibold text-[var(--text-primary)]">{v}</p>
              </div>
            ))}
          </div>
        )}

        {tab === "CLI" && (
          <pre className="overflow-x-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-shell)] p-4 font-mono text-xs leading-relaxed text-[var(--text-primary)]">
{`# Link OAuth provider & verify pool
.\\ucloud-fs.exe login --provider google
.\\ucloud-fs.exe status

# Mount virtual drive with 20 MiB striping enabled
.\\ucloud-fs.exe mount X: --auto-chunk`}
          </pre>
        )}
      </div>
    </div>
  );
}
