import { PROVIDERS } from "@/data/ucloud-spec";

export function ProviderMatrix() {
  return (
    <section id="providers" className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-card)] p-6">
      <h2 className="mb-4 text-lg font-bold text-[var(--text-primary)]">Provider Capability Matrix</h2>
      <div className="overflow-x-auto">
        <table className="w-full border-collapse text-left text-xs">
          <thead>
            <tr className="border-b border-[var(--border-subtle)] font-mono text-[var(--text-muted)]">
              <th className="py-2 pr-4">Provider</th>
              <th className="py-2 pr-4">Auth</th>
              <th className="py-2 pr-4">Delta Sync</th>
              <th className="py-2 pr-4">Upload Buffering</th>
              <th className="py-2">20 MiB Striping</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[var(--border-subtle)]">
            {PROVIDERS.map((p) => (
              <tr key={p.id}>
                <td className="py-3 pr-4 font-semibold text-[var(--text-primary)]">
                  <div className="flex items-center gap-2">
                    {/* eslint-disable-next-line @next/next/no-img-element */}
                    <img src={p.icon} alt="" width={16} height={16} className="h-4 w-4" />
                    <span>{p.name}</span>
                  </div>
                </td>
                <td className="py-3 pr-4 font-mono text-[var(--text-secondary)]">{p.auth}</td>
                <td className="py-3 pr-4 font-mono text-[var(--text-secondary)]">{p.deltaSync}</td>
                <td className="py-3 pr-4 font-mono text-[var(--text-secondary)]">{p.multipart}</td>
                <td className="py-3 font-mono text-[var(--status-success)]">
                  {p.striping ? "Supported" : "No"}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}
