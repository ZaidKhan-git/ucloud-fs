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
}

export interface BackendState {
  accounts: AccountInfo[];
  is_mounted: boolean;
  drive_letter: string;
  volume_label: string;
  enable_striping: boolean;
  high_security_mode: boolean;
  status_banner: string;
  telemetry: TelemetrySnapshot;
}

export const POOL_COLORS = ["#3b82f6", "#8b5cf6", "#10b981", "#f59e0b"];

export function formatGb(bytes: number): string {
  return `${(bytes / 1_073_741_824).toFixed(2)} GB`;
}
