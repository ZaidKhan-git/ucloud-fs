export type ProviderKind = "GoogleDrive" | "OneDrive" | "Dropbox" | "S3";
export type RoutingMode = "MostAvailable" | "RoundRobin" | "CustomPriority";
export type DeckTab = "Drive" | "Accounts" | "Activity" | "Settings";
export type ThemeMode = "light" | "dark";

export interface AccountInfo {
  account_id: string;
  provider: ProviderKind;
  used_bytes: number;
  limit_bytes: number;
  healthy: boolean;
  last_error: string | null;
  last_synced_unix: number | null;
}

export interface StorageBreakdown {
  photo_bytes: number;
  video_bytes: number;
  document_bytes: number;
}

export interface TelemetrySnapshot {
  ram_used_bytes: number;
  ram_ceiling_bytes: number;
  indexed_inodes: number;
  session_elapsed_secs: number;
  recent_events: string[];
  breakdown: StorageBreakdown;
  pending_uploads: number;
  pending_deletes: number;
  throttled_accounts: string[];
}

export interface BackendState {
  accounts: AccountInfo[];
  is_mounted: boolean;
  is_mounting: boolean;
  mount_pages_loaded: number;
  mount_files_loaded: number;
  mount_elapsed_secs: number;
  drive_letter: string;
  volume_label: string;
  enable_striping: boolean;
  high_security_mode: boolean;
  status_banner: string;
  telemetry: TelemetrySnapshot;
}

export const POOL_COLORS = ["#3b82f6", "#8b5cf6", "#10b981", "#f59e0b"];

export const CREATOR_NAME = "Khan Zaid";
export const REPO_URL = "https://github.com/ZaidKhan-git/ucloud-fs";
export const CLIENT_ID_GUIDE_URL =
  "https://github.com/ZaidKhan-git/ucloud-fs#how-to-create-your-own-google-oauth-client-id--secret";
export const CONTRIBUTING_URL =
  "https://github.com/ZaidKhan-git/ucloud-fs/blob/main/CONTRIBUTING.md";
export const WINFSP_DOWNLOAD_URL = "https://winfsp.dev/rel/";
export const WEBVIEW2_DOWNLOAD_URL =
  "https://developer.microsoft.com/en-us/microsoft-edge/webview2/#download-section";

export interface DependencyStatus {
  winfsp_installed: boolean;
  winfsp_path: string | null;
}

export function formatGb(bytes: number): string {
  return `${(bytes / 1_073_741_824).toFixed(2)} GB`;
}
