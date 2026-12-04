"use client";

import { useState } from "react";

export function PrereqChecklist() {
  const [os, setOs] = useState<"win11" | "win10">("win11");
  const [showBuild, setShowBuild] = useState(false);

  return (
    <section className="space-y-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-base font-bold text-[var(--text-primary)]">
          Prerequisites &amp; SmartScreen Note (Windows 10 / 11 x64)
        </h2>
        <div className="flex gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-card)] p-1 text-xs">
          {(["win11", "win10"] as const).map((key) => (
            <button
              key={key}
              type="button"
              onClick={() => setOs(key)}
              className={`cursor-pointer rounded-md px-3 py-1 font-medium transition-colors ${
                os === key
                  ? "bg-[var(--accent-primary)] text-white"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              {key === "win11" ? "Windows 11" : "Windows 10"}
            </button>
          ))}
        </div>
      </div>

      <ol className="space-y-2.5 text-sm text-[var(--text-secondary)]">
        <li>
          <strong className="text-[var(--text-primary)]">1. WinFsp v2.0+ (Required):</strong>{" "}
          Installs the Windows virtual filesystem driver (requires Administrator UAC prompt).{" "}
          <a
            href="https://winfsp.dev/rel/"
            target="_blank"
            rel="noreferrer"
            className="text-[var(--accent-primary)] underline"
          >
            Download WinFsp MSI
          </a>
        </li>
        <li>
          <strong className="text-[var(--text-primary)]">2. Microsoft Edge WebView2 Runtime:</strong>{" "}
          {os === "win11" ? (
            <span>Pre-installed on Windows 11. No extra download needed.</span>
          ) : (
            <span>
              Required for the Desktop GUI on Windows 10.{" "}
              <a
                href="https://developer.microsoft.com/en-us/microsoft-edge/webview2/#download-section"
                target="_blank"
                rel="noreferrer"
                className="text-[var(--accent-primary)] underline"
              >
                Get Evergreen Bootstrapper
              </a>
            </span>
          )}
        </li>
        <li className="text-xs text-[var(--status-warning)]">
          <strong>3. Unsigned Binary Note:</strong> Windows SmartScreen may show a warning on first
          launch because releases are not Authenticode-signed. Verify the SHA-256 hash above before
          running.
        </li>
      </ol>

      <div className="border-t border-[var(--border-subtle)] pt-3">
        <button
          type="button"
          onClick={() => setShowBuild((v) => !v)}
          className="cursor-pointer text-xs font-semibold text-[var(--accent-primary)] hover:underline"
        >
          {showBuild ? "Hide Build-From-Source Instructions ▲" : "Or Build From Source (Rust MSVC + Node 20+) ▼"}
        </button>
        {showBuild && (
          <pre className="mt-3 overflow-x-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-shell)] p-4 font-mono text-xs text-[var(--text-primary)]">
{`# Prerequisites: Rust (x86_64-pc-windows-msvc), VS C++ Build Tools, Node 20+, WinFsp Developer SDK
npm --prefix ui install
npm --prefix ui run build
cargo build --release --workspace`}
          </pre>
        )}
      </div>
    </section>
  );
}
