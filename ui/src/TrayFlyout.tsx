import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import logoMark from "./assets/logo-mark.svg";
import {
  BackendState,
  CREATOR_NAME,
  POOL_COLORS,
  REPO_URL,
  RoutingMode,
  formatGb,
} from "./types";

function readMountConfigFromStorage() {
  const driveLetter = localStorage.getItem("ucloud_drive_letter") || "X:";
  const volumeLabel = localStorage.getItem("ucloud_volume_label") || "CloudPool";
  const enableStriping = localStorage.getItem("ucloud_enable_striping") === "true";
  const highSecurityMode = localStorage.getItem("ucloud_high_security") === "true";
  const autoOpenExplorer = localStorage.getItem("ucloud_auto_open_explorer") === "true";
  const savedRouting = localStorage.getItem("ucloud_routing_mode");
  const routingMode: RoutingMode =
    savedRouting === "RoundRobin" || savedRouting === "CustomPriority"
      ? savedRouting
      : "MostAvailable";
  let priorityOrder: string[] | null = null;
  if (routingMode === "CustomPriority") {
    try {
      const parsed = JSON.parse(localStorage.getItem("ucloud_pool_priority_order") || "[]");
      if (Array.isArray(parsed)) {
        priorityOrder = parsed.filter((x): x is string => typeof x === "string");
      }
    } catch {
      priorityOrder = null;
    }
  }
  return {
    driveLetter,
    volumeLabel,
    enableStriping,
    highSecurityMode,
    autoOpenExplorer,
    routingMode,
    priorityOrder,
  };
}

export default function TrayFlyout() {
  const [state, setState] = useState<BackendState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const syncTheme = () => {
    const t = localStorage.getItem("ucloud_theme") === "dark" ? "dark" : "light";
    document.documentElement.setAttribute("data-theme", t);
  };

  const loadState = async () => {
    syncTheme();
    try {
      const next = await invoke<BackendState>("get_state");
      setState(next);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  };

  useEffect(() => {
    loadState();
    const unlistenPromise = listen("tray-shown", () => {
      loadState();
    });
    const onFocus = () => loadState();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
      unlistenPromise.then((u) => u());
    };
  }, []);

  const cfg = readMountConfigFromStorage();
  const isMounted = state?.is_mounted ?? false;
  const isMounting = state?.is_mounting ?? false;
  const activeLetter = state?.is_mounted ? state.drive_letter : cfg.driveLetter;
  const activeLabel = state?.is_mounted ? state.volume_label : cfg.volumeLabel;
  const accounts = state?.accounts ?? [];
  const totalUsed = accounts.reduce((acc, a) => acc + a.used_bytes, 0);
  const totalLimit = accounts.reduce((acc, a) => acc + a.limit_bytes, 0);

  async function handlePrimaryAction() {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      if (isMounted) {
        await invoke("open_in_explorer", { driveLetter: activeLetter });
      } else {
        await invoke("mount_drive", {
          driveLetter: cfg.driveLetter,
          volumeLabel: cfg.volumeLabel,
          enableStriping: cfg.enableStriping,
          highSecurityMode: cfg.highSecurityMode,
          routingMode: cfg.routingMode,
          priorityOrder: cfg.priorityOrder,
        });
        if (cfg.autoOpenExplorer) {
          invoke("open_in_explorer", { driveLetter: cfg.driveLetter }).catch(() => {});
        }
      }
      await loadState();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function handleDisconnect() {
    if (busy || !isMounted) return;
    setBusy(true);
    setError(null);
    try {
      await invoke("unmount_drive");
      await loadState();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex h-screen w-screen flex-col gap-[12px] overflow-hidden border border-[var(--border-strong)] bg-[var(--bg-shell)] p-[16px] text-[var(--text-primary)] select-none">
      {/* Header */}
      <div className="flex items-center gap-[10px]">
        <img src={logoMark} alt="UcloudFS" className="h-[38px] w-[38px] shrink-0" />
        <div className="min-w-0 flex-1">
          <div className="truncate text-[14px] font-semibold leading-[20px]">UcloudFS</div>
          <div className="truncate text-[11px] leading-[16px] text-[var(--text-muted)]">
            {activeLabel} ({activeLetter})
          </div>
        </div>
        <div
          className={`flex shrink-0 items-center gap-[6px] rounded-full px-[10px] py-[4px] text-[11px] leading-[16px] ${
            isMounted
              ? "bg-[var(--tint-success)] text-[var(--status-success)]"
              : "bg-[var(--tint-neutral)] text-[var(--text-secondary)]"
          }`}
        >
          <span
            className={`h-[7px] w-[7px] rounded-full ${
              isMounted ? "bg-[var(--status-success)]" : "bg-[var(--text-muted)]"
            }`}
          />
          <span>{isMounted ? `Connected · ${activeLetter}` : "Disconnected"}</span>
        </div>
      </div>

      {/* Drive Quick Actions */}
      <div className="flex flex-col gap-[10px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-panel)] px-[14px] py-[12px]">
        <div className="text-[11px] text-[var(--text-secondary)]">
          {isMounted
            ? (state?.telemetry.pending_uploads ?? 0) + (state?.telemetry.pending_deletes ?? 0) > 0
              ? `Syncing ${(state?.telemetry.pending_uploads ?? 0) + (state?.telemetry.pending_deletes ?? 0)} operations…`
              : "Mounted · Zero disk cache"
            : "Ready to mount · Zero disk cache"}
        </div>
        <div className="flex gap-[8px]">
          <button
            type="button"
            disabled={busy || (!isMounted && (accounts.length === 0 || isMounting))}
            onClick={handlePrimaryAction}
            className="flex-1 cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[12px] py-[7px] text-[12.5px] font-medium text-white hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {isMounted
              ? `Open Drive ${activeLetter}`
              : isMounting
                ? "Connecting..."
                : `Connect Drive ${cfg.driveLetter}`}
          </button>
          {isMounted && (
            <button
              type="button"
              disabled={busy}
              onClick={handleDisconnect}
              className="shrink-0 cursor-pointer rounded-[6px] bg-[var(--tint-danger)] px-[12px] py-[7px] text-[12.5px] font-medium text-[var(--status-danger)] hover:opacity-90 disabled:opacity-50"
            >
              Disconnect
            </button>
          )}
        </div>
        {error && (
          <div className="truncate text-[11px] text-[var(--status-danger)]" title={error}>
            {error}
          </div>
        )}
      </div>

      {/* Storage Pool */}
      <div className="flex min-h-0 flex-1 flex-col gap-[8px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-[14px]">
        <div className="flex items-center justify-between text-[12.5px]">
          <span className="font-medium">Storage Pool</span>
          <span className="font-mono text-[11.5px] text-[var(--text-secondary)]">
            {formatGb(totalUsed)} / {formatGb(totalLimit)}
          </span>
        </div>

        <div className="flex h-[10px] w-full gap-[2px] overflow-hidden rounded-full bg-[var(--bg-elevated)]">
          {totalLimit > 0 &&
            accounts.map((acc, idx) => {
              if (acc.used_bytes <= 0) return null;
              const pct = Math.max(0, (acc.used_bytes / totalLimit) * 100);
              return (
                <div
                  key={acc.account_id}
                  style={{
                    width: `${pct}%`,
                    minWidth: accounts.length <= 10 ? "6px" : "2px",
                    backgroundColor: POOL_COLORS[idx % POOL_COLORS.length],
                  }}
                  className="h-full rounded-[2px]"
                />
              );
            })}
        </div>

        <div className="flex flex-1 flex-col gap-[6px] overflow-y-auto pt-[2px]">
          {accounts.length === 0 ? (
            <div className="text-[11.5px] text-[var(--text-muted)]">
              No accounts linked yet. Open Command Deck to connect storage.
            </div>
          ) : (
            accounts.slice(0, 4).map((acc, idx) => (
              <div key={acc.account_id} className="flex items-center gap-[8px] text-[11px]">
                <span
                  className="h-[7px] w-[7px] shrink-0 rounded-full"
                  style={{ backgroundColor: POOL_COLORS[idx % POOL_COLORS.length] }}
                />
                <span className="min-w-0 flex-1 truncate">{acc.account_id}</span>
                <span className="shrink-0 font-mono text-[11px] text-[var(--text-muted)]">
                  {formatGb(acc.used_bytes)}
                </span>
              </div>
            ))
          )}
        </div>
      </div>

      {/* Footer Actions & Attribution */}
      <div className="flex flex-col gap-[8px]">
        <div className="flex gap-[8px]">
          <button
            type="button"
            onClick={() => invoke("show_command_deck", { tab: "Drive" })}
            className="flex-1 cursor-pointer rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-[12px] py-[7px] text-[12.5px] font-medium hover:border-[var(--accent-primary)]"
          >
            Open Command Deck
          </button>
          <button
            type="button"
            onClick={() => invoke("show_command_deck", { tab: "Settings" })}
            className="shrink-0 cursor-pointer rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-[12px] py-[7px] text-[12.5px] font-medium hover:border-[var(--accent-primary)]"
          >
            Settings
          </button>
        </div>
        <div className="flex items-center justify-between text-[10.5px] text-[var(--text-muted)]">
          <span>Created by {CREATOR_NAME}</span>
          <button
            type="button"
            onClick={() => invoke("open_external_url", { url: REPO_URL })}
            className="cursor-pointer text-[var(--accent-primary)] hover:underline"
          >
            GitHub Repo
          </button>
        </div>
      </div>
    </div>
  );
}
