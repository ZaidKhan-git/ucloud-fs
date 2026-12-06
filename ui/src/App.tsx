import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import logoMark from "./assets/logo-mark.svg";
import gdriveIcon from "./assets/provider-gdrive.svg";
import onedriveIcon from "./assets/provider-onedrive.svg";
import dropboxIcon from "./assets/provider-dropbox.svg";
import s3Icon from "./assets/provider-s3.svg";
import iconPlay from "./assets/icon-play.svg";
import iconCheck from "./assets/icon-check.svg";
import { Spinner } from "./Spinner";
import {
  AccountInfo,
  BackendState,
  CLIENT_ID_GUIDE_URL,
  CONTRIBUTING_URL,
  CREATOR_NAME,
  DeckTab,
  DependencyStatus,
  POOL_COLORS,
  ProviderKind,
  REPO_URL,
  RoutingMode,
  ThemeMode,
  WEBVIEW2_DOWNLOAD_URL,
  WINFSP_DOWNLOAD_URL,
  formatGb,
} from "./types";

const TABS: DeckTab[] = ["Drive", "Accounts", "Activity", "Settings"];

type OAuthSavedEntry = {
  clientId: string;
  clientSecret: string;
};

function readSavedOAuthMap(): Partial<Record<ProviderKind, OAuthSavedEntry>> {
  try {
    const raw = localStorage.getItem("ucloud_oauth_saved");
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object") return parsed;
    }
    // Migrate legacy single-pair keys if present
    const legacyId = localStorage.getItem("ucloud_oauth_client_id") || "";
    const legacySec = localStorage.getItem("ucloud_oauth_client_secret") || "";
    if (legacyId || legacySec) {
      return { GoogleDrive: { clientId: legacyId, clientSecret: legacySec } };
    }
  } catch {
    // ignore corrupt storage
  }
  return {};
}

function writeSavedOAuthEntry(provider: ProviderKind, entry: OAuthSavedEntry) {
  if (provider === "S3") return;
  const next = readSavedOAuthMap();
  next[provider] = {
    clientId: entry.clientId,
    clientSecret: entry.clientSecret,
  };
  localStorage.setItem("ucloud_oauth_saved", JSON.stringify(next));
}

function clearSavedOAuthStorage() {
  localStorage.removeItem("ucloud_oauth_saved");
  localStorage.removeItem("ucloud_oauth_use_default");
  localStorage.removeItem("ucloud_oauth_client_id");
  localStorage.removeItem("ucloud_oauth_client_secret");
}

function providerMeta(p: ProviderKind) {
  switch (p) {
    case "GoogleDrive":
      return { label: "Google Drive", icon: gdriveIcon };
    case "OneDrive":
      return { label: "OneDrive", icon: onedriveIcon };
    case "Dropbox":
      return { label: "Dropbox", icon: dropboxIcon };
    case "S3":
      return { label: "S3 Storage", icon: s3Icon };
  }
}

export default function App() {
  const [tab, setTab] = useState<DeckTab>("Drive");
  const [theme, setTheme] = useState<ThemeMode>(() => {
    const saved = localStorage.getItem("ucloud_theme");
    return saved === "dark" ? "dark" : "light";
  });
  const [driveLetter, setDriveLetter] = useState(
    () => localStorage.getItem("ucloud_drive_letter") || "X:",
  );
  const [volumeLabel, setVolumeLabel] = useState(
    () => localStorage.getItem("ucloud_volume_label") || "CloudPool",
  );
  const [enableStriping, setEnableStriping] = useState(
    () => localStorage.getItem("ucloud_enable_striping") === "true",
  );
  const [highSecurity, setHighSecurity] = useState(
    () => localStorage.getItem("ucloud_high_security") === "true",
  );
  const [autoOpenExplorer, setAutoOpenExplorer] = useState(
    () => localStorage.getItem("ucloud_auto_open_explorer") === "true",
  );
  const [routingMode, setRoutingMode] = useState<RoutingMode>(() => {
    const saved = localStorage.getItem("ucloud_routing_mode");
    if (saved === "RoundRobin" || saved === "CustomPriority" || saved === "MostAvailable") {
      return saved;
    }
    return localStorage.getItem("ucloud_custom_pool_priority") === "true"
      ? "CustomPriority"
      : "MostAvailable";
  });
  const [priorityOrder, setPriorityOrder] = useState<string[]>(() => {
    try {
      const raw = localStorage.getItem("ucloud_pool_priority_order");
      const parsed = raw ? JSON.parse(raw) : [];
      return Array.isArray(parsed) ? parsed.filter((x) => typeof x === "string") : [];
    } catch {
      return [];
    }
  });

  const [state, setState] = useState<BackendState>({
    accounts: [],
    is_mounted: false,
    is_mounting: false,
    mount_pages_loaded: 0,
    mount_files_loaded: 0,
    mount_elapsed_secs: 0,
    drive_letter: driveLetter,
    volume_label: volumeLabel,
    enable_striping: enableStriping,
    high_security_mode: highSecurity,
    status_banner: "Ready",
    telemetry: {
      ram_used_bytes: 0,
      ram_ceiling_bytes: 150 * 1024 * 1024,
      indexed_inodes: 0,
      session_elapsed_secs: 0,
      recent_events: [],
      breakdown: { photo_bytes: 0, video_bytes: 0, document_bytes: 0 },
      pending_uploads: 0,
      pending_deletes: 0,
      throttled_accounts: [],
    },
  });

  const [mountBusy, setMountBusy] = useState(false);
  const [syncBusy, setSyncBusy] = useState(false);
  const [refreshBusy, setRefreshBusy] = useState(false);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);
  const [showAdd, setShowAdd] = useState(false);
  const [showConnectPicker, setShowConnectPicker] = useState(false);
  const [showWelcome, setShowWelcome] = useState(false);
  const [wizardStep, setWizardStep] = useState<1 | 2 | 3>(1);
  const [wizardSuspended, setWizardSuspended] = useState(false);
  const [deps, setDeps] = useState<DependencyStatus | null>(null);
  const [depsBusy, setDepsBusy] = useState(false);
  const [stateLoaded, setStateLoaded] = useState(false);
  const [showHelp, setShowHelp] = useState(false);
  const dismissWelcome = (openHelp = false) => {
    localStorage.setItem("ucloud_welcomed_v3", "true");
    setShowWelcome(false);
    setWizardSuspended(false);
    if (openHelp) setShowHelp(true);
  };
  const refreshDeps = async () => {
    setDepsBusy(true);
    try {
      const res = await invoke<DependencyStatus>("check_dependencies");
      setDeps(res);
    } catch {
      // ignore
    } finally {
      setDepsBusy(false);
    }
  };
  const openExternal = (url: string) => {
    invoke("open_external_url", { url }).catch((e) => setErrorBanner(String(e)));
  };
  const [addProvider, setAddProvider] = useState<ProviderKind>("GoogleDrive");
  const [s3Name, setS3Name] = useState("");
  const [s3Bucket, setS3Bucket] = useState("");
  const [s3Region, setS3Region] = useState("auto");
  const [s3Endpoint, setS3Endpoint] = useState("");
  const [s3AccessKey, setS3AccessKey] = useState("");
  const [s3SecretKey, setS3SecretKey] = useState("");
  const [s3Prefix, setS3Prefix] = useState("ucloud-fs");
  const [s3QuotaGb, setS3QuotaGb] = useState("100");
  const addAttemptRef = useRef(0);
  const [rememberOAuth, setRememberOAuth] = useState(
    () => localStorage.getItem("ucloud_oauth_remember") === "true",
  );
  const [addClientId, setAddClientId] = useState(() => {
    if (localStorage.getItem("ucloud_oauth_remember") !== "true") return "";
    return readSavedOAuthMap().GoogleDrive?.clientId || "";
  });
  const [addClientSecret, setAddClientSecret] = useState(() => {
    if (localStorage.getItem("ucloud_oauth_remember") !== "true") return "";
    return readSavedOAuthMap().GoogleDrive?.clientSecret || "";
  });
  const [devUnlockOpen, setDevUnlockOpen] = useState(false);
  const [superuserAlias, setSuperuserAlias] = useState("");
  const [superuserPass, setSuperuserPass] = useState("");
  const [addBusy, setAddBusy] = useState(false);

  const handleSelectProvider = (prov: ProviderKind) => {
    setAddProvider(prov);
    if (prov !== "GoogleDrive") {
      setDevUnlockOpen(false);
    }
    if (prov === "S3") {
      return;
    }
    if (rememberOAuth) {
      const saved = readSavedOAuthMap()[prov];
      setAddClientId(saved?.clientId || "");
      setAddClientSecret(saved?.clientSecret || "");
    } else {
      setAddClientId("");
      setAddClientSecret("");
    }
  };

  const handleRememberOAuthChange = (checked: boolean) => {
    setRememberOAuth(checked);
    localStorage.setItem("ucloud_oauth_remember", String(checked));
    if (checked) {
      if (addProvider !== "S3") {
        writeSavedOAuthEntry(addProvider, {
          clientId: addClientId,
          clientSecret: addClientSecret,
        });
      }
    } else {
      clearSavedOAuthStorage();
    }
  };

  const handleClientIdChange = (v: string) => {
    setAddClientId(v);
    if (rememberOAuth && addProvider !== "S3") {
      writeSavedOAuthEntry(addProvider, {
        clientId: v,
        clientSecret: addClientSecret,
      });
    }
  };

  const handleClientSecretChange = (v: string) => {
    setAddClientSecret(v);
    if (rememberOAuth && addProvider !== "S3") {
      writeSavedOAuthEntry(addProvider, {
        clientId: addClientId,
        clientSecret: v,
      });
    }
  };

  useEffect(() => {
    if (state.is_mounted && showAdd) {
      setShowAdd(false);
    }
  }, [state.is_mounted, showAdd]);

  useEffect(() => {
    if (!showWelcome && !showHelp) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (showHelp) setShowHelp(false);
      else if (showWelcome) dismissWelcome(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [showWelcome, showHelp]);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    localStorage.setItem("ucloud_theme", theme);
  }, [theme]);

  useEffect(() => {
    localStorage.setItem("ucloud_drive_letter", driveLetter);
    localStorage.setItem("ucloud_volume_label", volumeLabel);
    localStorage.setItem("ucloud_enable_striping", String(enableStriping));
    localStorage.setItem("ucloud_high_security", String(highSecurity));
    localStorage.setItem("ucloud_auto_open_explorer", String(autoOpenExplorer));
    localStorage.setItem("ucloud_routing_mode", routingMode);
    localStorage.setItem("ucloud_pool_priority_order", JSON.stringify(priorityOrder));
  }, [driveLetter, volumeLabel, enableStriping, highSecurity, autoOpenExplorer, routingMode, priorityOrder]);

  useEffect(() => {
    const ids = state.accounts.map((a) => a.account_id);
    if (ids.length === 0) return;
    setPriorityOrder((prev) => {
      const filtered = prev.filter((id) => ids.includes(id));
      const missing = ids.filter((id) => !filtered.includes(id));
      const next = [...filtered, ...missing];
      if (next.length === prev.length && next.every((v, i) => v === prev[i])) {
        return prev;
      }
      return next;
    });
  }, [state.accounts]);

  async function refreshState() {
    try {
      const next = await invoke<BackendState>("get_state");
      setState(next);
      setStateLoaded(true);
      setErrorBanner(null);
    } catch (e) {
      setStateLoaded(true);
      setErrorBanner(String(e));
    }
  }

  useEffect(() => {
    if (!stateLoaded) return;
    if (localStorage.getItem("ucloud_welcomed_v3") !== "true") {
      setShowWelcome(true);
      refreshDeps();
    }
  }, [stateLoaded]);

  useEffect(() => {
    const unlistenPromise = listen<string>("navigate-tab", (ev) => {
      const target = ev.payload;
      if (target === "Drive" || target === "Accounts" || target === "Activity" || target === "Settings") {
        setTab(target);
      }
    });
    return () => {
      unlistenPromise.then((u) => u());
    };
  }, []);

  useEffect(() => {
    refreshState();
    const id = setInterval(() => {
      invoke<BackendState>("get_state")
        .then((next) => setState(next))
        .catch(() => {});
    }, 1500);
    return () => clearInterval(id);
  }, []);

  async function handleToggleMount() {
    if (mountBusy) return;
    setMountBusy(true);
    setErrorBanner(null);
    try {
      if (state.is_mounted) {
        await invoke("unmount_drive");
      } else {
        await invoke("mount_drive", {
          driveLetter,
          volumeLabel,
          enableStriping,
          highSecurityMode: highSecurity,
          routingMode,
          priorityOrder: routingMode === "CustomPriority" ? priorityOrder : null,
        });
        if (autoOpenExplorer) {
          invoke("open_in_explorer", { driveLetter }).catch(() => {});
        }
      }
      await refreshState();
    } catch (e) {
      setErrorBanner(String(e));
    } finally {
      setMountBusy(false);
    }
  }

  async function handleCancelMount() {
    try {
      await invoke("cancel_mount");
    } catch (e) {
      setErrorBanner(String(e));
    }
  }

  async function handleSyncNow() {
    if (syncBusy || !state.is_mounted) return;
    setSyncBusy(true);
    setErrorBanner(null);
    try {
      await invoke<string>("sync_now");
      await refreshState();
    } catch (e) {
      setErrorBanner(String(e));
    } finally {
      setSyncBusy(false);
    }
  }

  async function handleOpenExplorer() {
    try {
      await invoke("open_in_explorer", {
        driveLetter: state.is_mounted ? state.drive_letter : driveLetter,
      });
    } catch (e) {
      setErrorBanner(String(e));
    }
  }

  async function handleRefreshAccounts() {
    if (refreshBusy) return;
    setRefreshBusy(true);
    try {
      await Promise.all([
        (async () => {
          await invoke("refresh_accounts");
          await refreshState();
        })(),
        new Promise((resolve) => setTimeout(resolve, 1000)),
      ]);
    } catch (e) {
      setErrorBanner(String(e));
    } finally {
      setRefreshBusy(false);
    }
  }

  async function handleAddAccount() {
    if (addBusy) return;
    const attempt = ++addAttemptRef.current;
    setAddBusy(true);
    setErrorBanner(null);
    try {
      if (addProvider === "S3") {
        const parsedQuota = Number.parseFloat(s3QuotaGb);
        await invoke("add_s3_account", {
          displayName: s3Name,
          bucket: s3Bucket,
          region: s3Region,
          endpoint: s3Endpoint.trim() || null,
          accessKeyId: s3AccessKey,
          secretAccessKey: s3SecretKey,
          prefix: s3Prefix.trim() || null,
          quotaGb: Number.isFinite(parsedQuota) && parsedQuota > 0 ? parsedQuota : null,
        });
        if (addAttemptRef.current !== attempt) return;
        setS3Name("");
        setS3Bucket("");
        setS3Endpoint("");
        setS3AccessKey("");
        setS3SecretKey("");
      } else {
        await invoke("add_account", {
          provider: addProvider,
          clientId: addClientId.trim() || null,
          clientSecret: addClientSecret.trim() || null,
          superuserAlias: devUnlockOpen ? superuserAlias.trim() || null : null,
          superuserPassword: devUnlockOpen ? superuserPass : null,
        });
        if (addAttemptRef.current !== attempt) return;
        setSuperuserPass("");
        if (rememberOAuth) {
          writeSavedOAuthEntry(addProvider, {
            clientId: addClientId,
            clientSecret: addClientSecret,
          });
        } else {
          setAddClientId("");
          setAddClientSecret("");
        }
      }
      setShowAdd(false);
      await refreshState();
    } catch (e) {
      if (addAttemptRef.current !== attempt) return;
      const msg = String(e);
      if (!msg.includes("Authentication cancelled")) {
        setErrorBanner(msg);
      }
    } finally {
      if (addAttemptRef.current === attempt) {
        setAddBusy(false);
      }
    }
  }

  async function handleCancelAdd() {
    addAttemptRef.current += 1;
    setShowAdd(false);
    if (addBusy) {
      setAddBusy(false);
      await invoke("cancel_oauth").catch(() => {});
    }
  }

  async function handleRemoveAccount(email: string) {
    setErrorBanner(null);
    try {
      await invoke("remove_account", { email });
      await refreshState();
    } catch (e) {
      setErrorBanner(String(e));
    }
  }

  const totalUsed = state.accounts.reduce((s, a) => s + a.used_bytes, 0);
  const totalLimit = state.accounts.reduce((s, a) => s + a.limit_bytes, 0);
  const totalFree = Math.max(0, totalLimit - totalUsed);
  const appWindow = getCurrentWindow();

  return (
    <div className="flex h-full w-full flex-col overflow-hidden rounded-[8px] border border-[var(--border-strong)] bg-[var(--bg-shell)] text-[var(--text-primary)]">
      {/* Extended TitleBar */}
      <header
        data-tauri-drag-region
        className="flex h-[56px] shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-shell)] px-[16px]"
      >
        <div className="flex items-center gap-[20px]" data-tauri-drag-region>
          <div className="flex items-center gap-[8px]" data-tauri-drag-region>
            <img src={logoMark} alt="UcloudFS" className="h-[34px] w-[34px]" />
            <span className="text-[13px] font-medium leading-[18px] text-[var(--text-primary)]">
              UcloudFS
            </span>
          </div>

          {/* SelectorBar */}
          <nav className="flex items-center gap-[4px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-panel)] px-[4px] py-[3px]">
            {TABS.map((t) => {
              const active = tab === t;
              return (
                <button
                  key={t}
                  onClick={() => setTab(t)}
                  className={`cursor-pointer rounded-[6px] px-[12px] py-[5px] text-[13px] leading-[18px] transition-colors ${
                    active
                      ? "border border-[var(--border-strong)] bg-[var(--bg-card)] font-medium text-[var(--text-primary)] shadow-xs"
                      : "border border-transparent font-normal text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  {t}
                </button>
              );
            })}
          </nav>
        </div>

        <div className="flex items-center gap-[14px]">
          {/* StatusBadge */}
          <div
            className={`flex items-center gap-[6px] rounded-full px-[10px] py-[4px] text-[11px] leading-[16px] ${
              state.is_mounted
                ? "bg-[var(--tint-success)] text-[var(--status-success)]"
                : "bg-[var(--tint-neutral)] text-[var(--text-secondary)]"
            }`}
          >
            <span
              className={`h-[7px] w-[7px] rounded-full ${
                state.is_mounted
                  ? "bg-[var(--status-success)]"
                  : "bg-[var(--text-muted)]"
              }`}
            />
            <span>
              {state.is_mounted
                ? `Connected · ${state.drive_letter}`
                : "Disconnected"}
            </span>
          </div>

          {/* Help & Window Controls */}
          <div className="flex items-center gap-[10px] text-[var(--text-secondary)]">
            <button
              type="button"
              onClick={() => setShowHelp((v) => !v)}
              title="Help & Guide"
              aria-label="Help & Guide"
              className={`cursor-pointer rounded-[6px] border px-[7px] py-[2px] text-[12px] font-semibold ${
                showHelp
                  ? "border-[var(--accent-primary)] bg-[var(--tint-accent)] text-[var(--accent-primary)]"
                  : "border-[var(--border-subtle)] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)]"
              }`}
            >
              ?
            </button>
            <button
              onClick={() => appWindow.minimize()}
              title="Minimize"
              className="cursor-pointer rounded px-[6px] py-[2px] text-[12px] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)]"
            >
              —
            </button>
            <button
              onClick={() => appWindow.toggleMaximize()}
              title="Maximize"
              className="cursor-pointer rounded px-[6px] py-[2px] text-[12px] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)]"
            >
              □
            </button>
            <button
              onClick={() => appWindow.close()}
              title="Close"
              className="cursor-pointer rounded px-[6px] py-[2px] text-[14px] hover:bg-[var(--tint-danger)] hover:text-[var(--status-danger)]"
            >
              ×
            </button>
          </div>
        </div>
      </header>

      {/* Main Workspace */}
      <main className="flex-1 overflow-y-auto bg-[var(--bg-panel)] p-[20px]">
        {wizardSuspended && (
          <div className="mb-[12px] flex items-center justify-between gap-[10px] rounded-[6px] border border-[var(--accent-primary)] bg-[var(--tint-accent)] px-[12px] py-[8px] text-[12.5px] text-[var(--text-primary)]">
            <span>Setup Wizard paused while linking accounts ({state.accounts.length} linked).</span>
            <button
              type="button"
              onClick={() => {
                setWizardSuspended(false);
                setShowWelcome(true);
                setWizardStep(2);
              }}
              className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[10px] py-[4px] text-[12px] font-medium text-white hover:opacity-90"
            >
              ← Back to Setup Wizard
            </button>
          </div>
        )}
        {errorBanner && (
          <div className="mb-[12px] flex items-center justify-between gap-[10px] rounded-[6px] border border-[var(--status-danger)] bg-[var(--tint-danger)] px-[12px] py-[8px] text-[12.5px] text-[var(--status-danger)]">
            <span>{errorBanner}</span>
            <button
              type="button"
              aria-label="Dismiss"
              onClick={() => setErrorBanner(null)}
              className="cursor-pointer rounded px-[5px] py-[1px] text-[14px] leading-none hover:bg-black/10"
            >
              ×
            </button>
          </div>
        )}

        {tab === "Drive" && (
          <DriveView
            state={state}
            driveLetter={driveLetter}
            volumeLabel={volumeLabel}
            mountBusy={mountBusy}
            syncBusy={syncBusy}
            routingMode={routingMode}
            priorityOrder={priorityOrder}
            setPriorityOrder={setPriorityOrder}
            totalUsed={totalUsed}
            totalLimit={totalLimit}
            totalFree={totalFree}
            onToggleMount={handleToggleMount}
            onCancelMount={handleCancelMount}
            onSyncNow={handleSyncNow}
            onOpenExplorer={handleOpenExplorer}
            onOpenSettings={() => setTab("Settings")}
            onOpenExternal={openExternal}
          />
        )}

        {tab === "Accounts" && (
          <AccountsView
            state={state}
            showAdd={showAdd}
            setShowAdd={setShowAdd}
            showConnectPicker={showConnectPicker}
            setShowConnectPicker={setShowConnectPicker}
            onGoToDrive={() => setTab("Drive")}
            addProvider={addProvider}
            setAddProvider={handleSelectProvider}
            addClientId={addClientId}
            setAddClientId={handleClientIdChange}
            addClientSecret={addClientSecret}
            setAddClientSecret={handleClientSecretChange}
            devUnlockOpen={devUnlockOpen}
            setDevUnlockOpen={setDevUnlockOpen}
            superuserAlias={superuserAlias}
            setSuperuserAlias={setSuperuserAlias}
            superuserPass={superuserPass}
            setSuperuserPass={setSuperuserPass}
            onOpenExternal={openExternal}
            rememberOAuth={rememberOAuth}
            setRememberOAuth={handleRememberOAuthChange}
            s3Name={s3Name}
            setS3Name={setS3Name}
            s3Bucket={s3Bucket}
            setS3Bucket={setS3Bucket}
            s3Region={s3Region}
            setS3Region={setS3Region}
            s3Endpoint={s3Endpoint}
            setS3Endpoint={setS3Endpoint}
            s3AccessKey={s3AccessKey}
            setS3AccessKey={setS3AccessKey}
            s3SecretKey={s3SecretKey}
            setS3SecretKey={setS3SecretKey}
            s3Prefix={s3Prefix}
            setS3Prefix={setS3Prefix}
            s3QuotaGb={s3QuotaGb}
            setS3QuotaGb={setS3QuotaGb}
            addBusy={addBusy}
            refreshBusy={refreshBusy}
            onAdd={handleAddAccount}
            onCancelAdd={handleCancelAdd}
            onRemove={handleRemoveAccount}
            onRefresh={handleRefreshAccounts}
          />
        )}

        {tab === "Activity" && <ActivityView state={state} />}

        {tab === "Settings" && (
          <SettingsView
            theme={theme}
            setTheme={setTheme}
            driveLetter={driveLetter}
            setDriveLetter={setDriveLetter}
            volumeLabel={volumeLabel}
            setVolumeLabel={setVolumeLabel}
            enableStriping={enableStriping}
            setEnableStriping={setEnableStriping}
            highSecurity={highSecurity}
            setHighSecurity={setHighSecurity}
            autoOpenExplorer={autoOpenExplorer}
            setAutoOpenExplorer={setAutoOpenExplorer}
            routingMode={routingMode}
            setRoutingMode={setRoutingMode}
            isMounted={state.is_mounted}
          />
        )}
      </main>

      {showWelcome && !wizardSuspended && (
        <WelcomeWizardModal
          step={wizardStep}
          setStep={setWizardStep}
          deps={deps}
          depsBusy={depsBusy}
          onRefreshDeps={refreshDeps}
          onOpenExternal={openExternal}
          accountsCount={state.accounts.length}
          isMounted={state.is_mounted}
          driveLetter={driveLetter}
          setDriveLetter={setDriveLetter}
          volumeLabel={volumeLabel}
          setVolumeLabel={setVolumeLabel}
          onConnectAccount={() => {
            setWizardSuspended(true);
            setShowWelcome(false);
            setTab("Accounts");
            setShowConnectPicker(true);
          }}
          onFinish={() => dismissWelcome(false)}
          onOpenHelp={() => dismissWelcome(true)}
        />
      )}
      {showHelp && (
        <HelpModal
          driveLetter={driveLetter}
          onRunWizard={() => {
            setShowHelp(false);
            setWizardStep(1);
            setWizardSuspended(false);
            setShowWelcome(true);
          }}
          onOpenExternal={openExternal}
          onClose={() => setShowHelp(false)}
        />
      )}
    </div>
  );
}

function DriveView(props: {
  state: BackendState;
  driveLetter: string;
  volumeLabel: string;
  mountBusy: boolean;
  syncBusy: boolean;
  routingMode: RoutingMode;
  priorityOrder: string[];
  setPriorityOrder: (next: string[]) => void;
  totalUsed: number;
  totalLimit: number;
  totalFree: number;
  onToggleMount: () => void;
  onCancelMount: () => void;
  onSyncNow: () => void;
  onOpenExplorer: () => void;
  onOpenSettings: () => void;
  onOpenExternal: (url: string) => void;
}) {
  const {
    state,
    driveLetter,
    volumeLabel,
    mountBusy,
    syncBusy,
    routingMode,
    priorityOrder,
    setPriorityOrder,
    totalUsed,
    totalLimit,
    totalFree,
  } = props;
  const activeDrive = state.is_mounted ? state.drive_letter : driveLetter;
  const activeLabel = state.is_mounted ? state.volume_label : volumeLabel;
  const ramMb = (state.telemetry.ram_used_bytes / (1024 * 1024)).toFixed(1);
  const ceilMb = (state.telemetry.ram_ceiling_bytes / (1024 * 1024)).toFixed(0);
  const customPriority = routingMode === "CustomPriority";
  const canReorder = customPriority && !state.is_mounted && !mountBusy;
  const [dragIdx, setDragIdx] = useState<number | null>(null);

  useEffect(() => {
    if (!canReorder) {
      setDragIdx(null);
      return;
    }
    const cancel = () => setDragIdx(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setDragIdx(null);
    };
    window.addEventListener("blur", cancel);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("blur", cancel);
      window.removeEventListener("keydown", onKey);
    };
  }, [canReorder]);

  const orderedAccounts: AccountInfo[] = customPriority
    ? [
        ...priorityOrder
          .map((id) => state.accounts.find((a) => a.account_id === id))
          .filter((a): a is AccountInfo => Boolean(a)),
        ...state.accounts.filter((a) => !priorityOrder.includes(a.account_id)),
      ]
    : state.accounts;

  const healthyAccounts = orderedAccounts.filter((a) => a.healthy);
  const safetyMargin = 16 * 1024 * 1024;
  const nextUploadId =
    routingMode === "CustomPriority"
      ? (healthyAccounts.find((a) => Math.max(0, a.limit_bytes - a.used_bytes) > safetyMargin) ??
          healthyAccounts[0])?.account_id
      : routingMode === "RoundRobin"
        ? [...healthyAccounts].sort((a, b) => a.account_id.localeCompare(b.account_id))[0]?.account_id
        : [...healthyAccounts].sort(
            (a, b) =>
              Math.max(0, b.limit_bytes - b.used_bytes) - Math.max(0, a.limit_bytes - a.used_bytes),
          )[0]?.account_id;

  const moveAccount = (from: number, to: number) => {
    if (!canReorder || from === to || to < 0 || to >= orderedAccounts.length) return;
    const ids = orderedAccounts.map((a) => a.account_id);
    const [moved] = ids.splice(from, 1);
    ids.splice(to, 0, moved);
    setPriorityOrder(ids);
    setDragIdx(to);
  };

  return (
    <div className="flex h-full flex-col gap-[10px]">
      <div className="flex flex-1 min-h-0 gap-[16px]">
        {/* Left Primary Bay */}
        <div className="flex flex-[1.45] flex-col gap-[14px]">
          {/* Drive Volume Unit */}
          <section className="flex flex-col gap-[16px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[18px]">
            <div className="flex items-start justify-between gap-[12px]">
              <div className="flex items-center gap-[14px]">
                <img src={logoMark} alt="" className="h-[42px] w-[42px]" />
                <div className="flex flex-col gap-[3px]">
                  <h2 className="text-[16px] font-semibold leading-[22px] text-[var(--text-primary)]">
                    {state.is_mounted
                      ? `Drive ${activeDrive} — ${activeLabel}`
                      : `Drive ${activeDrive} is Ready to Connect`}
                  </h2>
                  <p className="text-[12.5px] text-[var(--text-secondary)]">
                    {state.is_mounted
                      ? "Mounted natively in Windows Explorer · Zero persistent disk cache"
                      : `${state.accounts.length} healthy account(s) ready (${formatGb(totalLimit)}).`}
                  </p>
                </div>
              </div>
              <button
                type="button"
                onClick={() => props.onOpenExternal(REPO_URL)}
                className="shrink-0 cursor-pointer text-[12px] font-semibold text-[#16a34a] hover:underline"
              >
                ★ Star on GitHub
              </button>
            </div>

            <div className="flex items-center gap-[10px]">
              {state.is_mounted ? (
                <>
                  <button
                    onClick={props.onOpenExplorer}
                    className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[8px] text-[13px] font-medium text-white hover:opacity-95"
                  >
                    Open Drive {activeDrive} in Explorer
                  </button>
                  <button
                    disabled={syncBusy}
                    onClick={props.onSyncNow}
                    className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[14px] py-[8px] text-[13px] font-medium text-[var(--text-primary)] hover:border-[var(--accent-primary)] disabled:opacity-50"
                  >
                    {syncBusy ? "Syncing..." : "Sync Now"}
                  </button>
                  <button
                    disabled={mountBusy}
                    onClick={props.onToggleMount}
                    className="cursor-pointer rounded-[6px] bg-[var(--tint-danger)] px-[14px] py-[8px] text-[13px] font-medium text-[var(--status-danger)] disabled:opacity-50"
                  >
                    {mountBusy ? "Disconnecting..." : "Disconnect"}
                  </button>
                </>
              ) : (
                <div className="flex w-full flex-col gap-[8px]">
                  <div className="flex flex-wrap items-center gap-[10px]">
                    {(() => {
                      const isConnecting = mountBusy || state.is_mounting;
                      return (
                        <>
                          <button
                            disabled={isConnecting}
                            onClick={props.onToggleMount}
                            className="inline-flex cursor-pointer items-center gap-[8px] rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[8px] text-[13px] font-medium text-white disabled:cursor-wait disabled:opacity-90"
                          >
                            {isConnecting && <Spinner variant="dither" size="sm" label="Connecting" />}
                            <span>{isConnecting ? "Connecting..." : `Connect Drive ${activeDrive}`}</span>
                          </button>
                          {isConnecting && (
                            <button
                              type="button"
                              onClick={props.onCancelMount}
                              className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[8px] text-[13px] font-medium text-[var(--status-danger)] hover:border-[var(--status-danger)]"
                            >
                              Cancel
                            </button>
                          )}
                        </>
                      );
                    })()}
                    <button
                      onClick={props.onOpenSettings}
                      className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[14px] py-[8px] text-[13px] font-medium text-[var(--text-primary)]"
                    >
                      Change Drive Letter
                    </button>
                  </div>
                  {(mountBusy || state.is_mounting) &&
                    (state.mount_elapsed_secs >= 5 || state.mount_pages_loaded >= 3) && (
                      <p className="text-[11.5px] text-[var(--text-secondary)]">
                        Taking longer due to indexing a large cloud file tree — please wait or cancel
                      </p>
                    )}
                </div>
              )}
            </div>
          </section>

        {/* Unified Pool Capacity */}
        <section className="flex flex-col gap-[10px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[16px]">
          <div className="flex items-center justify-between">
            <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">
              Unified Pool Capacity
            </h3>
            <span className="text-[12px] text-[var(--text-secondary)]">
              {formatGb(totalUsed)} used / {formatGb(totalLimit)} · {formatGb(totalFree)} free
            </span>
          </div>

          <div className="flex h-[12px] w-full gap-[2px] overflow-hidden rounded-[6px] bg-[var(--tint-neutral)]">
            {totalLimit > 0 &&
              state.accounts.map((acc, idx) => {
                if (acc.used_bytes <= 0) return null;
                const pct = Math.max(0, (acc.used_bytes / totalLimit) * 100);
                return (
                  <div
                    key={acc.account_id}
                    style={{
                      width: `${pct}%`,
                      minWidth: state.accounts.length <= 10 ? "6px" : "2px",
                      backgroundColor: POOL_COLORS[idx % POOL_COLORS.length],
                    }}
                    className="h-full rounded-[3px]"
                  />
                );
              })}
          </div>

          <div className="flex flex-wrap items-center gap-x-[14px] gap-y-[6px] text-[11.5px] text-[var(--text-secondary)]">
            {state.accounts.map((acc, idx) => (
              <span key={acc.account_id} className="flex items-center gap-[5px]">
                <span
                  className="inline-block h-[8px] w-[8px] rounded-full"
                  style={{ backgroundColor: POOL_COLORS[idx % POOL_COLORS.length] }}
                />
                {acc.account_id} ({formatGb(acc.used_bytes)})
              </span>
            ))}
            <span className="flex items-center gap-[5px]">
              <span className="inline-block h-[8px] w-[8px] rounded-full bg-[var(--border-strong)]" />
              Free ({formatGb(totalFree)})
            </span>
          </div>

          {state.is_mounted && (
            <div className="flex flex-wrap items-center gap-x-[14px] gap-y-[4px] border-t border-[var(--border-subtle)] pt-[8px] text-[11px] text-[var(--text-secondary)]">
              <span>Photos: {formatGb(state.telemetry.breakdown.photo_bytes)}</span>
              <span>Videos: {formatGb(state.telemetry.breakdown.video_bytes)}</span>
              <span>Docs &amp; Other: {formatGb(state.telemetry.breakdown.document_bytes)}</span>
            </div>
          )}
        </section>

        {/* Live Stream & Sync Strip */}
        <section className="flex items-center gap-[12px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[18px] py-[14px]">
          <img src={iconPlay} alt="" className="h-[16px] w-[16px]" />
          <div className="flex flex-col gap-[2px]">
            <span className="text-[13px] font-medium text-[var(--text-primary)]">
              {state.is_mounted
                ? "SharedBlockCache active · Progressive streaming ready"
                : "WinFsp v2.0 virtual filesystem driver ready · Local DPAPI vault unlocked"}
            </span>
            <span className="text-[11.5px] text-[var(--text-secondary)]">
              {ramMb} MB / {ceilMb} MB RAM buffer · {state.telemetry.indexed_inodes} indexed items · WinFsp v2.0 Healthy
            </span>
          </div>
        </section>
      </div>

      {/* Right Inspector: Pool Accounts */}
      <aside className="flex flex-1 flex-col gap-[10px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[18px] py-[16px]">
        <div className="flex items-center justify-between">
          <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">
            Pool Accounts ({orderedAccounts.length})
          </h3>
          <span className="rounded-full bg-[var(--tint-accent)] px-[8px] py-[2px] text-[11px] font-medium text-[var(--accent-primary)]">
            {routingMode === "CustomPriority"
              ? "Custom Priority"
              : routingMode === "RoundRobin"
                ? "Round-Robin"
                : "Smart Placement"}
          </span>
        </div>

        <div className="flex flex-col gap-[8px] overflow-y-auto">
          {orderedAccounts.length === 0 ? (
            <p className="text-[12px] text-[var(--text-secondary)]">
              No cloud accounts linked yet. Open the Accounts tab to link one.
            </p>
          ) : (
            orderedAccounts.map((acc, idx) => {
              const free = Math.max(0, acc.limit_bytes - acc.used_bytes);
              const isNext = acc.account_id === nextUploadId;
              const isDragging = dragIdx === idx;
              return (
                <div
                  key={acc.account_id}
                  data-pool-row-idx={idx}
                  className={`flex flex-col gap-[4px] rounded-[6px] border px-[12px] py-[10px] transition-colors ${
                    isDragging
                      ? "border-[var(--accent-primary)] bg-[var(--tint-accent)]"
                      : "border-[var(--border-subtle)] bg-[var(--bg-elevated)]"
                  }`}
                >
                  <div className="flex items-center justify-between gap-[8px]">
                    <div className="flex items-center gap-[6px] truncate">
                      {customPriority && (
                        <span
                          title={canReorder ? "Drag to reorder priority" : "Locked while mounted"}
                          onPointerDown={(e) => {
                            if (!canReorder) return;
                            e.currentTarget.setPointerCapture(e.pointerId);
                            setDragIdx(idx);
                          }}
                          onPointerMove={(e) => {
                            if (dragIdx === null || !canReorder) return;
                            const el = document.elementFromPoint(e.clientX, e.clientY);
                            const row = el?.closest("[data-pool-row-idx]") as HTMLElement | null;
                            if (!row) return;
                            const targetIdx = Number(row.dataset.poolRowIdx);
                            if (!Number.isNaN(targetIdx) && targetIdx !== dragIdx) {
                              moveAccount(dragIdx, targetIdx);
                            }
                          }}
                          onPointerUp={() => setDragIdx(null)}
                          onPointerCancel={() => setDragIdx(null)}
                          className={`touch-none select-none px-[2px] text-[12px] text-[var(--text-secondary)] ${
                            canReorder ? "cursor-grab active:cursor-grabbing" : "cursor-not-allowed opacity-40"
                          }`}
                        >
                          ⋮⋮
                        </span>
                      )}
                      <span
                        className="inline-block h-[8px] w-[8px] shrink-0 rounded-full"
                        style={{ backgroundColor: POOL_COLORS[idx % POOL_COLORS.length] }}
                      />
                      <span className="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                        {acc.account_id}
                      </span>
                    </div>
                    <div className="flex shrink-0 items-center gap-[6px]">
                      {customPriority && (
                        <div className="flex items-center gap-[2px]">
                          <button
                            type="button"
                            aria-label={`Move ${acc.account_id} up`}
                            disabled={!canReorder || idx === 0}
                            onClick={() => moveAccount(idx, idx - 1)}
                            className="cursor-pointer rounded px-[4px] py-[1px] text-[10px] text-[var(--text-secondary)] hover:bg-[var(--bg-card)] disabled:cursor-not-allowed disabled:opacity-35"
                          >
                            ▲
                          </button>
                          <button
                            type="button"
                            aria-label={`Move ${acc.account_id} down`}
                            disabled={!canReorder || idx === orderedAccounts.length - 1}
                            onClick={() => moveAccount(idx, idx + 1)}
                            className="cursor-pointer rounded px-[4px] py-[1px] text-[10px] text-[var(--text-secondary)] hover:bg-[var(--bg-card)] disabled:cursor-not-allowed disabled:opacity-35"
                          >
                            ▼
                          </button>
                        </div>
                      )}
                      <span
                        title={acc.last_error ?? undefined}
                        className="flex shrink-0 items-center gap-[5px] text-[11px] font-medium"
                        style={{
                          color: !acc.healthy
                            ? "var(--status-danger)"
                            : isNext
                              ? "var(--accent-primary)"
                              : "var(--status-success)",
                        }}
                      >
                        <span
                          className="inline-block h-[7px] w-[7px] rounded-full"
                          style={{
                            backgroundColor: !acc.healthy
                              ? "var(--status-danger)"
                              : isNext
                                ? "var(--accent-primary)"
                                : "var(--status-success)",
                          }}
                        />
                        {!acc.healthy ? "Error" : isNext ? "Next uploads" : "Healthy"}
                      </span>
                    </div>
                  </div>
                  <span className="text-[11.5px] text-[var(--text-secondary)]">
                    {formatGb(acc.used_bytes)} / {formatGb(acc.limit_bytes)} · {formatGb(free)} free
                  </span>
                </div>
              );
            })
          )}
        </div>
      </aside>
      </div>
      <div className="flex items-center justify-between px-[4px] text-[11.5px] text-[var(--text-muted)]">
        <span>Zero local disk cache · Encrypted in-memory tokens</span>
        <button
          type="button"
          onClick={() => props.onOpenExternal(CONTRIBUTING_URL)}
          className="cursor-pointer text-[var(--accent-primary)] hover:underline"
        >
          Become a contributor
        </button>
      </div>
    </div>
  );
}

function AccountsView(props: {
  state: BackendState;
  showAdd: boolean;
  setShowAdd: (v: boolean) => void;
  showConnectPicker: boolean;
  setShowConnectPicker: (v: boolean) => void;
  onGoToDrive: () => void;
  addProvider: ProviderKind;
  setAddProvider: (p: ProviderKind) => void;
  addClientId: string;
  setAddClientId: (v: string) => void;
  addClientSecret: string;
  setAddClientSecret: (v: string) => void;
  devUnlockOpen: boolean;
  setDevUnlockOpen: (v: boolean) => void;
  superuserAlias: string;
  setSuperuserAlias: (v: string) => void;
  superuserPass: string;
  setSuperuserPass: (v: string) => void;
  onOpenExternal: (url: string) => void;
  rememberOAuth: boolean;
  setRememberOAuth: (v: boolean) => void;
  s3Name: string;
  setS3Name: (v: string) => void;
  s3Bucket: string;
  setS3Bucket: (v: string) => void;
  s3Region: string;
  setS3Region: (v: string) => void;
  s3Endpoint: string;
  setS3Endpoint: (v: string) => void;
  s3AccessKey: string;
  setS3AccessKey: (v: string) => void;
  s3SecretKey: string;
  setS3SecretKey: (v: string) => void;
  s3Prefix: string;
  setS3Prefix: (v: string) => void;
  s3QuotaGb: string;
  setS3QuotaGb: (v: string) => void;
  addBusy: boolean;
  refreshBusy: boolean;
  onAdd: () => void;
  onCancelAdd: () => void;
  onRemove: (email: string) => void;
  onRefresh: () => void;
}) {
  const { state } = props;
  const providers = [
    ["GoogleDrive", "Google Drive", "1-Click Sign In · Ready", gdriveIcon],
    ["OneDrive", "OneDrive", "Beta · Own App ID", onedriveIcon],
    ["Dropbox", "Dropbox", "Beta · Own App ID", dropboxIcon],
    ["S3", "S3 Storage", "R2, MinIO, B2, AWS S3", s3Icon],
  ] as const;

  const selectProviderForLogin = (prov: ProviderKind) => {
    if (props.addBusy || state.is_mounted) return;
    props.setAddProvider(prov);
    props.setShowAdd(true);
    props.setShowConnectPicker(false);
    requestAnimationFrame(() => {
      document.getElementById("add-provider-section")?.scrollIntoView({ behavior: "smooth", block: "nearest" });
    });
  };

  return (
    <div className="flex flex-col gap-[14px]">
      {props.showConnectPicker && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-[16px]"
          onClick={() => props.setShowConnectPicker(false)}
        >
          <div
            className="flex w-full max-w-[400px] flex-col gap-[12px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-[18px] shadow-xl"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between">
              <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
                {state.is_mounted ? "Disconnect Drive to Add Accounts" : "Choose a Cloud Provider"}
              </h3>
              <button
                type="button"
                aria-label="Close"
                onClick={() => props.setShowConnectPicker(false)}
                className="cursor-pointer rounded px-[6px] py-[2px] text-[14px] text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)]"
              >
                ×
              </button>
            </div>
            {state.is_mounted ? (
              <>
                <p className="text-[12.5px] leading-[18px] text-[var(--text-secondary)]">
                  Your virtual drive ({state.drive_letter}) is currently mounted. Disconnect the drive first so the unified storage pool can safely register a new account.
                </p>
                <div className="flex justify-end gap-[8px] pt-[4px]">
                  <button
                    type="button"
                    onClick={() => props.setShowConnectPicker(false)}
                    className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[6px] text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                  >
                    Close
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      props.setShowConnectPicker(false);
                      props.onGoToDrive();
                    }}
                    className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[12px] py-[6px] text-[12px] font-medium text-white hover:opacity-90"
                  >
                    Go to Drive
                  </button>
                </div>
              </>
            ) : (
              <>
                <p className="text-[12px] text-[var(--text-secondary)]">
                  Select a storage provider to continue to its sign-in section.
                </p>
                <div className="flex flex-col gap-[8px]">
                  {providers.map(([prov, title, sub, icon]) => (
                    <button
                      key={prov}
                      onClick={() => selectProviderForLogin(prov)}
                      className="flex cursor-pointer items-center gap-[12px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[10px] text-left hover:border-[var(--accent-primary)] hover:bg-[var(--tint-accent)]"
                    >
                      <img src={icon} alt={title} className="h-[22px] w-[22px]" />
                      <div>
                        <div className="text-[13px] font-medium text-[var(--text-primary)]">{title}</div>
                        <div className="text-[11px] text-[var(--text-secondary)]">{sub}</div>
                      </div>
                    </button>
                  ))}
                </div>
              </>
            )}
          </div>
        </div>
      )}

      <section className="flex flex-col gap-[12px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[18px]">
        <div className="flex items-center justify-between gap-[12px]">
          <div>
            <h2 className="text-[16px] font-semibold text-[var(--text-primary)]">
              Cloud Accounts &amp; Providers
            </h2>
            <p className="text-[12px] text-[var(--text-secondary)]">
              Add cloud accounts with 1 click. All healthy accounts pool into Drive {state.drive_letter} automatically.
            </p>
          </div>
          <div className="flex items-center gap-[8px]">
            {props.refreshBusy && (
              <span className="text-[11.5px] font-medium text-[var(--accent-primary)]">
                Refreshing...
              </span>
            )}
            <button
              disabled={props.refreshBusy}
              onClick={props.onRefresh}
              className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[7px] text-[12.5px] text-[var(--text-primary)] disabled:opacity-50"
            >
              Refresh
            </button>
            <button
              disabled={props.addBusy}
              onClick={() => props.setShowConnectPicker(true)}
              className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[8px] text-[13px] font-medium text-white disabled:opacity-50"
            >
              + Connect
            </button>
          </div>
        </div>

        <div className="flex flex-col gap-[8px]">
          {state.accounts.length === 0 ? (
            <p className="text-[12.5px] text-[var(--text-secondary)]">
              No accounts linked yet. Click + Connect above to add a storage provider.
            </p>
          ) : (
            state.accounts.map((acc: AccountInfo) => {
              const meta = providerMeta(acc.provider);
              return (
                <div
                  key={acc.account_id}
                  className="flex items-center justify-between rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[14px] py-[10px]"
                >
                  <div className="flex items-center gap-[10px]">
                    <img src={meta.icon} alt={meta.label} className="h-[18px] w-[18px]" />
                    <div>
                      <div className="text-[13px] font-medium text-[var(--text-primary)]">
                        {acc.account_id}
                      </div>
                      <div className="text-[11.5px] text-[var(--text-secondary)]">
                        {meta.label} · {formatGb(acc.used_bytes)} / {formatGb(acc.limit_bytes)} used
                        {!acc.healthy && acc.last_error ? ` · ${acc.last_error}` : ""}
                      </div>
                    </div>
                  </div>

                  <div className="flex items-center gap-[10px]">
                    {!acc.healthy ? (
                      <span
                        title={acc.last_error ?? undefined}
                        className="flex items-center gap-[6px] px-[4px] py-[3px] text-[11.5px] font-medium text-[var(--status-danger)]"
                      >
                        <span className="inline-block h-[7px] w-[7px] rounded-full bg-[var(--status-danger)]" />
                        Error
                      </span>
                    ) : state.is_mounted ? (
                      <span className="rounded-full bg-[var(--tint-success)] px-[10px] py-[3px] text-[11px] text-[var(--status-success)]">
                        Connected · {state.drive_letter}
                      </span>
                    ) : (
                      <span className="flex items-center gap-[6px] px-[4px] py-[3px] text-[11.5px] font-medium text-[var(--status-success)]">
                        <span className="inline-block h-[7px] w-[7px] rounded-full bg-[var(--status-success)]" />
                        Ready
                      </span>
                    )}
                    <button
                      disabled={state.is_mounted}
                      onClick={() => props.onRemove(acc.account_id)}
                      className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[5px] text-[12px] text-[var(--text-secondary)] hover:text-[var(--status-danger)] disabled:opacity-40"
                    >
                      Remove
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </section>

      {/* Add Storage Provider */}
      <section
        id="add-provider-section"
        className="flex flex-col gap-[10px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[16px]"
      >
        <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">
          Add Storage Provider
        </h3>
        <div className="grid grid-cols-2 gap-[10px]">
          {providers.map(([prov, title, sub, icon]) => {
            const active = props.showAdd && props.addProvider === prov;
            return (
              <div
                key={prov}
                className={`flex items-center gap-[10px] rounded-[6px] border px-[12px] py-[10px] text-left ${
                  active
                    ? "border-[var(--accent-primary)] bg-[var(--tint-accent)]"
                    : "border-[var(--border-subtle)] bg-[var(--bg-elevated)]"
                }`}
              >
                <img src={icon} alt={title} className="h-[20px] w-[20px]" />
                <div>
                  <div className="text-[13px] font-medium text-[var(--text-primary)]">{title}</div>
                  <div className="text-[11px] text-[var(--text-secondary)]">{sub}</div>
                </div>
              </div>
            );
          })}
        </div>

        {props.showAdd && (
          <div className="mt-[6px] flex flex-col gap-[10px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-panel)] p-[14px]">
            {props.addProvider === "S3" ? (
              <div className="grid grid-cols-2 gap-[10px]">
                <input
                  type="text"
                  placeholder="Display Name (e.g. Cloudflare R2)"
                  value={props.s3Name}
                  onChange={(e) => props.setS3Name(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="text"
                  placeholder="Bucket Name"
                  value={props.s3Bucket}
                  onChange={(e) => props.setS3Bucket(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="text"
                  placeholder="Region (e.g. auto or us-east-1)"
                  value={props.s3Region}
                  onChange={(e) => props.setS3Region(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="text"
                  placeholder="Endpoint URL (optional for AWS S3)"
                  value={props.s3Endpoint}
                  onChange={(e) => props.setS3Endpoint(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="text"
                  placeholder="Access Key ID"
                  value={props.s3AccessKey}
                  onChange={(e) => props.setS3AccessKey(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="password"
                  placeholder="Secret Access Key"
                  value={props.s3SecretKey}
                  onChange={(e) => props.setS3SecretKey(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="text"
                  placeholder="Prefix (default: ucloud-fs)"
                  value={props.s3Prefix}
                  onChange={(e) => props.setS3Prefix(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
                <input
                  type="number"
                  min="1"
                  placeholder="Quota Limit GB (default: 100)"
                  value={props.s3QuotaGb}
                  onChange={(e) => props.setS3QuotaGb(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                />
              </div>
            ) : (
              <>
                {!props.devUnlockOpen && (
                  <div className="grid grid-cols-2 gap-[10px]">
                    <input
                      type="text"
                      placeholder="OAuth Client ID"
                      value={props.addClientId}
                      onChange={(e) => props.setAddClientId(e.target.value)}
                      className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                    />
                    <input
                      type="password"
                      placeholder="OAuth Client Secret (optional for PKCE)"
                      value={props.addClientSecret}
                      onChange={(e) => props.setAddClientSecret(e.target.value)}
                      className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                    />
                  </div>
                )}
                {props.devUnlockOpen && props.addProvider === "GoogleDrive" && (
                  <div className="grid grid-cols-2 gap-[10px]">
                    <input
                      type="text"
                      placeholder="Developer Alias"
                      value={props.superuserAlias}
                      onChange={(e) => props.setSuperuserAlias(e.target.value)}
                      className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                    />
                    <input
                      type="password"
                      placeholder="Developer Password"
                      value={props.superuserPass}
                      onChange={(e) => props.setSuperuserPass(e.target.value)}
                      className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[10px] py-[6px] text-[12.5px] text-[var(--text-primary)]"
                    />
                  </div>
                )}
                <div className="flex flex-wrap items-center justify-between gap-[8px] text-[12px]">
                  <button
                    type="button"
                    onClick={() => props.onOpenExternal(CLIENT_ID_GUIDE_URL)}
                    className="cursor-pointer text-[var(--accent-primary)] hover:underline"
                  >
                    How to generate Client Id and Client Secret?
                  </button>
                  {props.addProvider === "GoogleDrive" && (
                    <button
                      type="button"
                      onClick={() => props.setDevUnlockOpen(!props.devUnlockOpen)}
                      className="cursor-pointer text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:underline"
                    >
                      {props.devUnlockOpen ? "Use custom Client ID" : "Developer Unlock"}
                    </button>
                  )}
                </div>
                <label className="flex cursor-pointer items-center gap-[8px] text-[12px] text-[var(--text-secondary)]">
                  <input
                    type="checkbox"
                    checked={props.rememberOAuth}
                    onChange={(e) => props.setRememberOAuth(e.target.checked)}
                  />
                  Remember me (reuse last OAuth credentials)
                </label>
              </>
            )}
            <div className="flex items-center gap-[8px]">
              <button
                disabled={props.addBusy}
                onClick={props.onAdd}
                className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[7px] text-[12.5px] font-medium text-white disabled:opacity-50"
              >
                {props.addBusy
                  ? props.addProvider === "S3"
                    ? "Connecting..."
                    : "Authenticating..."
                  : props.addProvider === "S3"
                    ? "Connect Bucket"
                    : "Authenticate"}
              </button>
              <button
                onClick={props.onCancelAdd}
                className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[12px] py-[7px] text-[12.5px] text-[var(--text-secondary)]"
              >
                Cancel
              </button>
            </div>
          </div>
        )}
      </section>
    </div>
  );
}

function ActivityView({ state }: { state: BackendState }) {
  const ramMb = (state.telemetry.ram_used_bytes / (1024 * 1024)).toFixed(1);
  const ceilMb = (state.telemetry.ram_ceiling_bytes / (1024 * 1024)).toFixed(0);
  const ramPct = Math.min(
    100,
    (state.telemetry.ram_used_bytes / Math.max(1, state.telemetry.ram_ceiling_bytes)) * 100,
  );
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  async function handleCopyLog() {
    const eventsText =
      state.telemetry.recent_events.length === 0
        ? `Current Status: ${state.status_banner}`
        : [...state.telemetry.recent_events].reverse().join("\n");
    const payload = [
      `UcloudFS Activity Log`,
      `Mount: ${state.is_mounted ? `Connected (${state.drive_letter})` : "Disconnected"}`,
      `RAM Cache: ${ramMb} MB / ${ceilMb} MB`,
      `Indexed Inodes: ${state.telemetry.indexed_inodes}`,
      `--- Events ---`,
      eventsText,
    ].join("\n");

    let ok = false;
    try {
      await navigator.clipboard.writeText(payload);
      ok = true;
    } catch {
      try {
        const ta = document.createElement("textarea");
        ta.value = payload;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        ok = document.execCommand("copy");
        document.body.removeChild(ta);
      } catch {
        ok = false;
      }
    }
    if (ok) {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      setCopied(true);
      copyTimerRef.current = window.setTimeout(() => setCopied(false), 1500);
    }
  }

  return (
    <div className="flex h-full gap-[16px]">
      <section className="flex flex-[1.4] flex-col gap-[10px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[18px]">
        <div className="flex items-center justify-between gap-[10px]">
          <h2 className="text-[15px] font-semibold text-[var(--text-primary)]">
            Recent Activity &amp; Streaming
          </h2>
          <button
            type="button"
            onClick={handleCopyLog}
            className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[4px] text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--accent-primary)] hover:text-[var(--text-primary)]"
          >
            {copied ? "Copied!" : "Copy Log"}
          </button>
        </div>
        <div className="flex flex-col gap-[8px] overflow-y-auto">
          {state.telemetry.recent_events.length === 0 ? (
            <p className="text-[12.5px] text-[var(--text-secondary)]">
              Current Status: {state.status_banner}
            </p>
          ) : (
            [...state.telemetry.recent_events].reverse().map((ev, i) => (
              <div
                key={i}
                className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[8px] text-[12px] text-[var(--text-primary)]"
              >
                {ev}
              </div>
            ))
          )}
        </div>
      </section>

      <aside className="flex flex-1 flex-col gap-[14px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[18px]">
        <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
          System Health &amp; Cache
        </h3>
        <div className="flex flex-col gap-[6px]">
          <div className="flex justify-between text-[12.5px]">
            <span>Streaming Memory Buffer</span>
            <span className="font-medium">
              {ramMb} / {ceilMb} MB
            </span>
          </div>
          <div className="h-[8px] w-full overflow-hidden rounded-full bg-[var(--tint-neutral)]">
            <div
              className="h-full rounded-full bg-[var(--accent-primary)]"
              style={{ width: `${ramPct}%` }}
            />
          </div>
          <p className="text-[11px] text-[var(--text-secondary)]">
            Purged automatically on Disconnect or Quit.
          </p>
        </div>

        <div className="flex flex-col gap-[8px]">
          <h4 className="text-[13px] font-semibold text-[var(--text-primary)]">
            Diagnostic Checks
          </h4>
          {["WinFsp Driver (v2.0+)", "Windows DPAPI Vault", "Cloud API Roundtrip"].map(
            (check) => (
              <div key={check} className="flex items-center gap-[8px] text-[12px]">
                <img src={iconCheck} alt="" className="h-[14px] w-[14px]" />
                <span>{check}</span>
              </div>
            ),
          )}
          <div className="text-[11.5px] text-[var(--text-secondary)]">
            Indexed Inodes: {state.telemetry.indexed_inodes}
          </div>
          <div className="text-[11.5px] text-[var(--text-secondary)]">
            Pending Mutations: {state.telemetry.pending_uploads} uploads · {state.telemetry.pending_deletes} deletes
          </div>
          {state.telemetry.throttled_accounts.length > 0 && (
            <div className="text-[11.5px] text-[var(--status-danger)]">
              Throttle Cooldown: {state.telemetry.throttled_accounts.join(", ")}
            </div>
          )}
        </div>
      </aside>
    </div>
  );
}

function ToggleSwitch(props: {
  checked: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-label={props.label}
      aria-checked={props.checked}
      disabled={props.disabled}
      onClick={() => props.onChange(!props.checked)}
      className={`relative mt-[2px] inline-flex h-[20px] w-[38px] shrink-0 cursor-pointer items-center rounded-full border transition-colors disabled:cursor-not-allowed disabled:opacity-50 ${
        props.checked
          ? "border-[var(--accent-primary)] bg-[var(--accent-primary)]"
          : "border-[var(--border-strong)] bg-[var(--tint-neutral)]"
      }`}
    >
      <span
        className={`inline-block h-[14px] w-[14px] rounded-full bg-white shadow-sm transition-transform ${
          props.checked ? "translate-x-[20px]" : "translate-x-[2px]"
        }`}
      />
    </button>
  );
}

function SettingsView(props: {
  theme: ThemeMode;
  setTheme: (m: ThemeMode) => void;
  driveLetter: string;
  setDriveLetter: (v: string) => void;
  volumeLabel: string;
  setVolumeLabel: (v: string) => void;
  enableStriping: boolean;
  setEnableStriping: (v: boolean) => void;
  highSecurity: boolean;
  setHighSecurity: (v: boolean) => void;
  autoOpenExplorer: boolean;
  setAutoOpenExplorer: (v: boolean) => void;
  routingMode: RoutingMode;
  setRoutingMode: (m: RoutingMode) => void;
  isMounted: boolean;
}) {
  const [showResetConfirm, setShowResetConfirm] = useState(false);
  const [resetBusy, setResetBusy] = useState(false);
  const [resetError, setResetError] = useState<string | null>(null);
  const [feedbackText, setFeedbackText] = useState("");
  const [feedbackMsg, setFeedbackMsg] = useState<string | null>(null);
  const [copiedEmail, setCopiedEmail] = useState(false);

  async function handleFactoryReset() {
    if (resetBusy) return;
    setResetBusy(true);
    setResetError(null);
    try {
      await invoke("reset_app_data");
      Object.keys(localStorage)
        .filter((k) => k.startsWith("ucloud_"))
        .forEach((k) => localStorage.removeItem(k));
      window.location.reload();
    } catch (e) {
      setResetError(String(e));
      setResetBusy(false);
    }
  }

  return (
    <div className="flex flex-col gap-[14px]">
      <section className="flex items-center justify-between rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[16px]">
        <div>
          <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">
            Appearance · Theme (Dark / Light)
          </h3>
          <p className="text-[12px] text-[var(--text-secondary)]">
            Switch between Dark and Light mode · Persisted across restarts
          </p>
        </div>
        <div className="flex gap-[6px]">
          {(["light", "dark"] as const).map((m) => (
            <button
              key={m}
              onClick={() => props.setTheme(m)}
              className={`cursor-pointer rounded-[6px] border px-[12px] py-[6px] text-[12.5px] capitalize ${
                props.theme === m
                  ? "border-[var(--accent-primary)] bg-[var(--tint-accent)] font-medium text-[var(--accent-primary)]"
                  : "border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)]"
              }`}
            >
              {m}
            </button>
          ))}
        </div>
      </section>

      <section className="flex flex-col gap-[14px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[18px]">
        <div>
          <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
            Drive &amp; Privacy Settings
          </h3>
          <p className="text-[12px] text-[var(--text-secondary)]">
            Everyday defaults stay active out of the box. Advanced storage behaviors are tucked below.
          </p>
        </div>

        <div className="flex items-center justify-between gap-[16px] border-t border-[var(--border-subtle)] pt-[12px]">
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              Windows Drive Letter &amp; Volume Name
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)]">
              Choose an unused letter and label displayed in File Explorer
            </div>
          </div>
          <div className="flex gap-[8px]">
            <input
              disabled={props.isMounted}
              value={props.driveLetter}
              onChange={(e) => props.setDriveLetter(e.target.value)}
              className="w-[70px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[6px] text-[12.5px] disabled:opacity-50"
            />
            <input
              disabled={props.isMounted}
              value={props.volumeLabel}
              onChange={(e) => props.setVolumeLabel(e.target.value)}
              className="w-[140px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[6px] text-[12.5px] disabled:opacity-50"
            />
          </div>
        </div>

        <div className="flex items-start justify-between gap-[16px] border-t border-[var(--border-subtle)] pt-[12px]">
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              Combine Space for Oversized Files (Striping)
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)]">
              Off by default · Splits files larger than any single account across multiple drives. Warning: split files can only be opened through UcloudFS, not on the web.
            </div>
          </div>
          <ToggleSwitch
            label="Combine Space for Oversized Files (Striping)"
            disabled={props.isMounted}
            checked={props.enableStriping}
            onChange={props.setEnableStriping}
          />
        </div>

        <div className="flex items-start justify-between gap-[16px] border-t border-[var(--border-subtle)] pt-[12px]">
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              Auto-Lock Drive After 10 Hours (Privacy Mode)
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)]">
              Off by default · Automatically disconnects your drive and purges in-memory caches after 10 hours.
            </div>
          </div>
          <ToggleSwitch
            label="Auto-Lock Drive After 10 Hours (Privacy Mode)"
            disabled={props.isMounted}
            checked={props.highSecurity}
            onChange={props.setHighSecurity}
          />
        </div>

        <div className="flex items-start justify-between gap-[16px] border-t border-[var(--border-subtle)] pt-[12px]">
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              Auto-Open Explorer on Mount
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)]">
              Automatically open your mounted drive in Windows File Explorer when connecting.
            </div>
          </div>
          <ToggleSwitch
            label="Auto-Open Explorer on Mount"
            checked={props.autoOpenExplorer}
            onChange={props.setAutoOpenExplorer}
          />
        </div>

        <div className="flex items-start justify-between gap-[16px] border-t border-[var(--border-subtle)] pt-[12px]">
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              Upload Routing Policy
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)]">
              Most Free routes to the largest available account · Round-Robin balances uploads evenly · Custom Priority lets you drag-reorder accounts on the Drive page.
            </div>
          </div>
          <select
            aria-label="Upload Routing Policy"
            value={props.routingMode}
            disabled={props.isMounted}
            onChange={(e) => props.setRoutingMode(e.target.value as RoutingMode)}
            style={{ colorScheme: props.theme }}
            className="shrink-0 cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[6px] text-[12px] text-[var(--text-primary)] focus:border-[var(--accent-primary)] focus:outline-none disabled:cursor-not-allowed disabled:opacity-50"
          >
            <option value="MostAvailable">Most Free</option>
            <option value="RoundRobin">Round-Robin</option>
            <option value="CustomPriority">Custom Priority</option>
          </select>
        </div>
      </section>

      <section className="flex flex-col gap-[10px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-[20px] py-[18px]">
        <div>
          <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
            Feedback
          </h3>
          <p className="text-[12px] text-[var(--text-secondary)]">
            Share your experience or report an issue directly on GitHub, or email{" "}
            <span className="font-mono text-[var(--text-primary)]">ucloudfs@gmail.com</span>.
          </p>
        </div>
        <textarea
          rows={3}
          placeholder="Tell us how UcloudFS is working for you..."
          value={feedbackText}
          onChange={(e) => setFeedbackText(e.target.value)}
          className="w-full rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[8px] text-[12.5px] text-[var(--text-primary)] focus:border-[var(--accent-primary)] focus:outline-none"
        />
        <div className="flex flex-wrap items-center justify-between gap-[8px]">
          <div className="flex items-center gap-[8px]">
            <button
              type="button"
              disabled={!feedbackText.trim()}
              onClick={async () => {
                setFeedbackMsg(null);
                try {
                  await invoke("submit_feedback", { message: feedbackText });
                  setFeedbackText("");
                  setFeedbackMsg("Opened feedback form in your browser.");
                } catch (e) {
                  setFeedbackMsg(String(e));
                }
              }}
              className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[12px] py-[6px] text-[12.5px] font-medium text-white disabled:opacity-50"
            >
              Send Feedback
            </button>
            <button
              type="button"
              onClick={() => {
                navigator.clipboard?.writeText("ucloudfs@gmail.com");
                setCopiedEmail(true);
                setTimeout(() => setCopiedEmail(false), 2000);
              }}
              className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[6px] text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            >
              {copiedEmail ? "Copied ucloudfs@gmail.com" : "Copy ucloudfs@gmail.com"}
            </button>
          </div>
          {feedbackMsg && (
            <span className="text-[11.5px] text-[var(--text-secondary)]">{feedbackMsg}</span>
          )}
        </div>
      </section>

      <section className="flex items-center justify-between gap-[16px] rounded-[8px] border border-[var(--status-danger)]/40 bg-[var(--bg-card)] px-[20px] py-[16px]">
        <div>
          <div className="text-[13px] font-medium text-[var(--text-primary)]">
            Reset App Data
          </div>
          <div className="text-[11.5px] text-[var(--text-secondary)]">
            Disconnect any mounted drive, erase all saved accounts &amp; preferences, and restart as if freshly downloaded.
          </div>
        </div>
        <button
          type="button"
          onClick={() => {
            setResetError(null);
            setShowResetConfirm(true);
          }}
          className="shrink-0 cursor-pointer rounded-[6px] border border-[var(--status-danger)] bg-[var(--tint-danger)] px-[12px] py-[6px] text-[12px] font-medium text-[var(--status-danger)] hover:opacity-90"
        >
          Format &amp; Reset App
        </button>
      </section>

      {showResetConfirm && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-[16px]"
          onClick={() => !resetBusy && setShowResetConfirm(false)}
        >
          <div
            className="flex w-full max-w-[420px] flex-col gap-[12px] rounded-[8px] border border-[var(--border-strong)] bg-[var(--bg-card)] p-[20px] shadow-xl"
            onClick={(e) => e.stopPropagation()}
          >
            <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
              Format &amp; Reset UcloudFS?
            </h3>
            <p className="text-[12.5px] leading-[18px] text-[var(--text-secondary)]">
              This will disconnect any active virtual drive, delete your local encrypted vault (<code>vault.enc</code>) and saved credentials, clear all app settings, and relaunch the Welcome Setup Wizard. Your <code>.env</code> file will not be touched.
            </p>
            {resetError && (
              <div className="rounded-[6px] border border-[var(--status-danger)] bg-[var(--tint-danger)] px-[10px] py-[6px] text-[11.5px] text-[var(--status-danger)]">
                {resetError}
              </div>
            )}
            <div className="flex justify-end gap-[8px] pt-[4px]">
              <button
                type="button"
                disabled={resetBusy}
                onClick={() => setShowResetConfirm(false)}
                className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[6px] text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                Cancel
              </button>
              <button
                type="button"
                disabled={resetBusy}
                onClick={handleFactoryReset}
                className="cursor-pointer rounded-[6px] bg-[var(--status-danger)] px-[14px] py-[6px] text-[12px] font-medium text-white hover:opacity-90 disabled:opacity-50"
              >
                {resetBusy ? "Resetting..." : "Confirm Format & Reset"}
              </button>
            </div>
          </div>
        </div>
      )}

      <div className="flex items-center justify-between px-[4px] text-[11.5px] text-[var(--text-muted)]">
        <span>UcloudFS · Created by {CREATOR_NAME}</span>
        <div className="flex items-center gap-[14px]">
          <button
            type="button"
            onClick={() => invoke("open_external_url", { url: CONTRIBUTING_URL })}
            className="cursor-pointer text-[var(--accent-primary)] hover:underline"
          >
            Become a contributor
          </button>
          <button
            type="button"
            onClick={() => invoke("open_external_url", { url: REPO_URL })}
            className="cursor-pointer text-[var(--accent-primary)] hover:underline"
          >
            Official GitHub Repository
          </button>
        </div>
      </div>
    </div>
  );
}

function WelcomeWizardModal(props: {
  step: 1 | 2 | 3;
  setStep: (s: 1 | 2 | 3) => void;
  deps: DependencyStatus | null;
  depsBusy: boolean;
  onRefreshDeps: () => void;
  onOpenExternal: (url: string) => void;
  accountsCount: number;
  isMounted: boolean;
  driveLetter: string;
  setDriveLetter: (v: string) => void;
  volumeLabel: string;
  setVolumeLabel: (v: string) => void;
  onConnectAccount: () => void;
  onFinish: () => void;
  onOpenHelp: () => void;
}) {
  const letters = "DEFGHIJKLMNOPQRSTUVWXYZ".split("").map((l) => `${l}:`);
  const winfspOk = props.deps?.winfsp_installed ?? false;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-[16px]"
      onClick={props.onFinish}
    >
      <div
        className="flex w-full max-w-[580px] flex-col gap-[16px] rounded-[8px] border border-[var(--border-strong)] bg-[var(--bg-panel)] px-[26px] py-[24px] shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-[12px]">
            <img src={logoMark} alt="UcloudFS" className="h-[46px] w-[46px]" />
            <div>
              <h2 className="text-[16px] font-semibold leading-[22px] text-[var(--text-primary)]">
                Welcome to UcloudFS
              </h2>
              <p className="text-[11.5px] leading-[16px] text-[var(--text-secondary)]">
                Merge your cloud storage into one native Windows drive · Created by {CREATOR_NAME}
              </p>
            </div>
          </div>
          <button
            type="button"
            aria-label="Skip Setup"
            onClick={props.onFinish}
            className="cursor-pointer rounded px-[6px] py-[2px] text-[14px] text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)]"
          >
            ×
          </button>
        </div>

        {/* 3-Step Pill Bar */}
        <div className="flex flex-wrap gap-[8px]">
          {(
            [
              [1, "1. WinFsp & Dependencies"],
              [2, "2. Connect Accounts"],
              [3, "3. Pick Drive Letter"],
            ] as const
          ).map(([num, label]) => {
            const active = props.step === num;
            return (
              <button
                key={num}
                type="button"
                onClick={() => props.setStep(num)}
                className={`cursor-pointer rounded-full px-[11px] py-[5px] text-[11px] leading-[16px] ${
                  active
                    ? "bg-[var(--tint-accent)] font-medium text-[var(--accent-primary)]"
                    : "border border-[var(--border-subtle)] bg-[var(--bg-card)] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                }`}
              >
                {label}
              </button>
            );
          })}
        </div>

        {/* Step Content */}
        {props.step === 1 && (
          <div className="flex flex-col gap-[12px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-[18px]">
            <div className="flex items-center justify-between gap-[10px]">
              <div className="flex items-center gap-[8px]">
                {winfspOk ? (
                  <img src={iconCheck} alt="OK" className="h-[16px] w-[16px]" />
                ) : (
                  <span className="inline-block h-[10px] w-[10px] rounded-full bg-[var(--status-danger)]" />
                )}
                <span className="text-[14px] font-semibold text-[var(--text-primary)]">
                  {props.deps === null
                    ? "Checking Windows Dependencies..."
                    : winfspOk
                      ? "WinFsp Virtual Drive Driver Detected"
                      : "WinFsp Required to Mount Drive"}
                </span>
              </div>
              <button
                type="button"
                disabled={props.depsBusy}
                onClick={props.onRefreshDeps}
                className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[4px] text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                {props.depsBusy ? "Checking..." : "Re-check"}
              </button>
            </div>

            <p className="text-[12.5px] leading-[18px] text-[var(--text-secondary)]">
              {winfspOk
                ? "Your PC can mount cloud drives directly into File Explorer without filling your SSD with cached copies."
                : "Download and install WinFsp (v2.0+) to mount your unified cloud pool as a native Windows drive letter."}
            </p>

            <div className="flex flex-wrap items-center justify-between gap-[8px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-[12px] py-[10px] text-[11.5px]">
              <div className="text-[var(--text-secondary)]">
                <strong className="text-[var(--text-primary)]">WebView2 Runtime:</strong> Active ·{" "}
                <strong className="text-[var(--text-primary)]">WinFsp:</strong>{" "}
                {winfspOk ? "Installed" : "Not detected"}
              </div>
              <div className="flex gap-[8px]">
                <button
                  type="button"
                  onClick={() => props.onOpenExternal(WINFSP_DOWNLOAD_URL)}
                  className="cursor-pointer rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-[10px] py-[5px] text-[11.5px] font-medium text-[var(--text-primary)] hover:border-[var(--accent-primary)]"
                >
                  Download WinFsp
                </button>
                <button
                  type="button"
                  onClick={() => props.onOpenExternal(WEBVIEW2_DOWNLOAD_URL)}
                  className="cursor-pointer rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-[10px] py-[5px] text-[11.5px] font-medium text-[var(--text-primary)] hover:border-[var(--accent-primary)]"
                >
                  Download WebView2
                </button>
              </div>
            </div>
          </div>
        )}

        {props.step === 2 && (
          <div className="flex flex-col gap-[12px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-[18px]">
            <div className="text-[14px] font-semibold text-[var(--text-primary)]">
              Connect Your Cloud Storage Accounts
            </div>
            <p className="text-[12.5px] leading-[18px] text-[var(--text-secondary)]">
              Link Google Drive, OneDrive, Dropbox, or any S3-compatible bucket (AWS S3, Cloudflare R2, MinIO, Backblaze B2). You currently have{" "}
              <strong className="text-[var(--text-primary)]">{props.accountsCount}</strong> account(s) linked.
            </p>
            <div className="flex items-center justify-between gap-[10px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-shell)] px-[12px] py-[10px]">
              <span className="text-[11.5px] text-[var(--text-secondary)]">
                {props.isMounted
                  ? "Drive is currently mounted; disconnect before adding more accounts."
                  : "Opens the Accounts tab so you can sign in and return here."}
              </span>
              <button
                type="button"
                disabled={props.isMounted}
                onClick={props.onConnectAccount}
                className="shrink-0 cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[12px] py-[6px] text-[12px] font-medium text-white hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50"
              >
                + Connect Account
              </button>
            </div>
          </div>
        )}

        {props.step === 3 && (
          <div className="flex flex-col gap-[12px] rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-[18px]">
            <div className="text-[14px] font-semibold text-[var(--text-primary)]">
              Choose Drive Letter &amp; Volume Label
            </div>
            <p className="text-[12.5px] leading-[18px] text-[var(--text-secondary)]">
              Pick the Windows drive letter where your unified cloud pool will appear in File Explorer.
            </p>
            <div className="grid grid-cols-2 gap-[12px]">
              <label className="flex flex-col gap-[4px] text-[11.5px] text-[var(--text-secondary)]">
                <span>Drive Letter</span>
                <select
                  value={props.driveLetter}
                  disabled={props.isMounted}
                  onChange={(e) => props.setDriveLetter(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[7px] text-[12.5px] text-[var(--text-primary)] disabled:opacity-50"
                >
                  {letters.map((l) => (
                    <option key={l} value={l}>
                      {l}
                    </option>
                  ))}
                </select>
              </label>
              <label className="flex flex-col gap-[4px] text-[11.5px] text-[var(--text-secondary)]">
                <span>Volume Label</span>
                <input
                  type="text"
                  value={props.volumeLabel}
                  disabled={props.isMounted}
                  onChange={(e) => props.setVolumeLabel(e.target.value)}
                  className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[10px] py-[7px] text-[12.5px] text-[var(--text-primary)] disabled:opacity-50"
                />
              </label>
            </div>
          </div>
        )}

        {/* Footer */}
        <div className="flex items-center justify-between gap-[10px] pt-[2px]">
          <div className="flex items-center gap-[10px] text-[11px] text-[var(--text-muted)]">
            <span>Step {props.step} of 3</span>
            <span>·</span>
            <button
              type="button"
              onClick={() => props.onOpenExternal(REPO_URL)}
              className="cursor-pointer text-[var(--accent-primary)] hover:underline"
            >
              GitHub Repo
            </button>
          </div>
          <div className="flex gap-[8px]">
            <button
              type="button"
              onClick={props.onOpenHelp}
              className="cursor-pointer rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-[12px] py-[7px] text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            >
              Help Guide
            </button>
            {props.step > 1 && (
              <button
                type="button"
                onClick={() => props.setStep((props.step - 1) as 1 | 2 | 3)}
                className="cursor-pointer rounded-[6px] border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-[12px] py-[7px] text-[12px] text-[var(--text-primary)]"
              >
                ← Back
              </button>
            )}
            {props.step < 3 ? (
              <button
                type="button"
                onClick={() => props.setStep((props.step + 1) as 1 | 2 | 3)}
                className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[7px] text-[12px] font-medium text-white hover:opacity-90"
              >
                Continue →
              </button>
            ) : (
              <button
                type="button"
                onClick={props.onFinish}
                className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[7px] text-[12px] font-medium text-white hover:opacity-90"
              >
                Finish &amp; Launch
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

function HelpModal(props: {
  driveLetter: string;
  onRunWizard: () => void;
  onOpenExternal: (url: string) => void;
  onClose: () => void;
}) {
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-[16px]"
      onClick={props.onClose}
    >
      <div
        className="flex max-h-[85vh] w-full max-w-[540px] flex-col gap-[14px] overflow-y-auto rounded-[8px] border border-[var(--border-subtle)] bg-[var(--bg-card)] p-[20px] shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-[var(--border-subtle)] pb-[10px]">
          <div className="flex items-center gap-[8px]">
            <img src={logoMark} alt="UcloudFS" className="h-[22px] w-[22px]" />
            <h2 className="text-[15px] font-semibold text-[var(--text-primary)]">
              UcloudFS Guide &amp; Capabilities
            </h2>
          </div>
          <button
            type="button"
            aria-label="Close"
            onClick={props.onClose}
            className="cursor-pointer rounded px-[6px] py-[2px] text-[14px] text-[var(--text-secondary)] hover:bg-[var(--bg-elevated)] hover:text-[var(--text-primary)]"
          >
            ×
          </button>
        </div>

        <section className="flex flex-col gap-[6px]">
          <h3 className="text-[13px] font-semibold text-[var(--text-primary)]">How to Use Effectively</h3>
          <ul className="flex flex-col gap-[5px] text-[12px] leading-[17px] text-[var(--text-secondary)]">
            <li>• <strong className="text-[var(--text-primary)]">1. Connect Accounts first:</strong> Link all Google Drive, OneDrive, Dropbox, or S3 accounts before mounting ({props.driveLetter || "X:"}). Disconnect the drive to add more accounts.</li>
            <li>• <strong className="text-[var(--text-primary)]">2. Pick a Routing Policy:</strong> Use <em>Most Free</em> for maximum headroom, <em>Round-Robin</em> to balance traffic, or <em>Custom Priority</em> to drag-reorder accounts on the Drive tab.</li>
            <li>• <strong className="text-[var(--text-primary)]">3. Large File Striping:</strong> Files over 20 MiB prompt to stripe across accounts for parallel throughput; toggle High Security in Settings to enforce strict encryption.</li>
            <li>• <strong className="text-[var(--text-primary)]">4. Sync &amp; RAM Buffer:</strong> Click <em>Sync Now</em> after external web uploads to refresh metadata, and watch RAM Cache telemetry on the Drive tab.</li>
          </ul>
        </section>

        <section className="flex flex-col gap-[6px] rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-[12px]">
          <h3 className="text-[13px] font-semibold text-[var(--text-primary)]">
            CLI-Only Capabilities (<code className="text-[11.5px]">ucloud-fs.exe</code>)
          </h3>
          <p className="text-[11.5px] leading-[17px] text-[var(--text-secondary)]">
            Some advanced workflows are available only in the command-line binary and are not exposed in this desktop UI:
          </p>
          <ul className="flex flex-col gap-[5px] text-[12px] leading-[17px] text-[var(--text-secondary)]">
            <li>• <strong className="text-[var(--text-primary)]">Passphrase Vault (<code className="text-[11px]">UCLOUD_PASSPHRASE</code>):</strong> Enables Argon2id + ChaCha20-Poly1305 passphrase-encrypted vaults in CLI. Note: this GUI uses Windows DPAPI only and cannot unlock passphrase-encrypted vaults.</li>
            <li>• <strong className="text-[var(--text-primary)]">Headless Auto-Chunking:</strong> <code className="text-[11px]">ucloud-fs mount --auto-chunk</code> accepts &gt;20 MiB striping automatically without modal prompts.</li>
            <li>• <strong className="text-[var(--text-primary)]">Direct CLI Commands:</strong> <code className="text-[11px]">login</code>, <code className="text-[11px]">add-account</code>, <code className="text-[11px]">status</code>, <code className="text-[11px]">mount</code>, <code className="text-[11px]">set-credentials</code>, <code className="text-[11px]">test-live</code>, <code className="text-[11px]">remove-account</code>, <code className="text-[11px]">prune-accounts</code>, and <code className="text-[11px]">clear-accounts</code>. (S3 buckets and routing-policy selection are configured here in the GUI.)</li>
          </ul>
        </section>

        <div className="flex items-center justify-between gap-[10px]">
          <div className="flex items-center gap-[8px] text-[11px] text-[var(--text-muted)]">
            <span>Created by {CREATOR_NAME}</span>
            <span>·</span>
            <button
              type="button"
              onClick={() => props.onOpenExternal(REPO_URL)}
              className="cursor-pointer text-[var(--accent-primary)] hover:underline"
            >
              GitHub Repository
            </button>
          </div>
          <div className="flex gap-[8px]">
            <button
              type="button"
              onClick={props.onRunWizard}
              className="cursor-pointer rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-[12px] py-[6px] text-[12px] text-[var(--text-primary)] hover:border-[var(--accent-primary)]"
            >
              Run Setup Wizard
            </button>
            <button
              type="button"
              onClick={props.onClose}
              className="cursor-pointer rounded-[6px] bg-[var(--accent-primary)] px-[14px] py-[6px] text-[12px] font-medium text-white hover:opacity-90"
            >
              Done
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
