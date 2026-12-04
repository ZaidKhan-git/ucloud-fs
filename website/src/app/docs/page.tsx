import { CliBuilder } from "@/components/docs/CliBuilder";
import { ProviderMatrix } from "@/components/docs/ProviderMatrix";

const SECTIONS = [
  { href: "#quickstart", label: "Quickstart & Setup Wizard" },
  { href: "#oauth", label: "Google OAuth Setup Guide" },
  { href: "#cli-builder", label: "Live CLI Command Builder" },
  { href: "#providers", label: "Provider Capability Matrix" },
  { href: "#architecture", label: "Security & 150 MB RAM Buffer" },
];

export default function DocsPage() {
  return (
    <div className="mx-auto grid max-w-6xl grid-cols-1 gap-6 px-4 py-8 sm:gap-8 sm:px-6 sm:py-12 lg:grid-cols-[240px_minmax(0,1fr)]">
      {/* Sidebar */}
      <aside className="h-fit rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-4 lg:sticky lg:top-20">
        <p className="mb-2.5 font-mono text-[11px] font-bold tracking-wider text-[var(--text-muted)]">
          DOCUMENTATION
        </p>
        <nav className="flex flex-row flex-wrap gap-2 text-xs sm:text-sm lg:flex-col">
          {SECTIONS.map((s) => (
            <a
              key={s.href}
              href={s.href}
              className="rounded-md bg-[var(--bg-card)] px-2.5 py-1.5 text-[var(--text-secondary)] transition-colors hover:text-[var(--accent-primary)] lg:bg-transparent lg:px-0 lg:py-0"
            >
              {s.label}
            </a>
          ))}
        </nav>
      </aside>

      {/* Main Content */}
      <div className="min-w-0 space-y-8">
        <div>
          <h1 className="text-3xl font-extrabold tracking-tight text-[var(--text-primary)]">
            Documentation &amp; Interactive CLI Builder
          </h1>
          <p className="mt-2 text-sm text-[var(--text-secondary)]">
            Setup guides, Google OAuth credentials, provider compatibility, and architecture details
            for UcloudFS on Windows 10 / 11 (x64).
          </p>
        </div>

        <section id="quickstart" className="space-y-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-6">
          <h2 className="text-lg font-bold text-[var(--text-primary)]">
            Quickstart (Desktop GUI)
          </h2>
          <ol className="list-inside list-decimal space-y-1.5 text-sm text-[var(--text-secondary)]">
            <li>Install WinFsp v2.0+ (and WebView2 on Windows 10) from the Download page.</li>
            <li>Launch <code className="font-mono text-xs">ucloud-fs-desktop.exe</code> and complete the 3-step Setup Wizard.</li>
            <li>Open the <strong>Accounts</strong> tab to connect Google Drive, OneDrive, Dropbox, or an S3 bucket.</li>
            <li>Click <strong>Connect Drive X:</strong> on the <strong>Drive</strong> tab to mount your unified pool in Explorer.</li>
          </ol>
        </section>

        <section id="oauth" className="space-y-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-6">
          <h2 className="text-lg font-bold text-[var(--text-primary)]">
            Google OAuth Client ID &amp; Secret Setup
          </h2>
          <p className="text-sm text-[var(--text-secondary)]">
            UcloudFS does not embed personal OAuth secrets in source code. You can use the built-in
            app or supply your own Google Cloud Desktop OAuth credentials via <code className="font-mono text-xs">.env</code>{" "}
            or <code className="font-mono text-xs">ucloud-fs.exe set-credentials</code>:
          </p>
          <pre className="overflow-x-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-shell)] p-4 font-mono text-xs text-[var(--text-primary)]">
{`UCLOUD_GOOGLE_CLIENT_ID=your-client-id.apps.googleusercontent.com
UCLOUD_GOOGLE_CLIENT_SECRET=your-client-secret`}
          </pre>
        </section>

        <CliBuilder />
        <ProviderMatrix />

        <section id="architecture" className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-5">
            <h3 className="text-sm font-bold text-[var(--text-primary)]">Zero Disk Cache &amp; 150 MB Ceiling</h3>
            <p className="mt-1.5 text-xs leading-relaxed text-[var(--text-secondary)]">
              Reads stream through <code className="font-mono">SharedBlockCache</code> (512 KB range blocks)
              and <code className="font-mono">MemoryBackpressureValve</code> (configured 150 MB RAM ceiling).
              Writes stream through <code className="font-mono">EphemeralWriteHandle</code> without caching files to disk.
            </p>
          </div>
          <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-5">
            <h3 className="text-sm font-bold text-[var(--text-primary)]">Encrypted Credential Vault</h3>
            <p className="mt-1.5 text-xs leading-relaxed text-[var(--text-secondary)]">
              Desktop credentials in <code className="font-mono">vault.enc</code> use Windows DPAPI.
              CLI mode supports <code className="font-mono">Argon2id</code> +{" "}
              <code className="font-mono">ChaCha20-Poly1305</code> with{" "}
              <code className="font-mono">ZeroizeOnDrop</code> via <code className="font-mono">UCLOUD_PASSPHRASE</code>.
            </p>
          </div>
        </section>
      </div>
    </div>
  );
}
