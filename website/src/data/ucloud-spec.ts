export const POOL_COLORS = ["#3b82f6", "#8b5cf6", "#10b981", "#f59e0b"] as const;

export const REPO_URL = "https://github.com/ZaidKhan-git/ucloud-fs";

export interface ProviderSpec {
  id: "google" | "onedrive" | "dropbox" | "s3";
  name: string;
  icon: string;
  auth: string;
  deltaSync: string;
  multipart: string;
  striping: boolean;
  sampleFreeGb: number;
  sampleTotalGb: number;
  color: string;
}

export const PROVIDERS: ProviderSpec[] = [
  {
    id: "google",
    name: "Google Drive",
    icon: "/assets/provider-gdrive.svg",
    auth: "OAuth 2.0 PKCE (.env or built-in)",
    deltaSync: "changes.list token",
    multipart: "Resumable upload",
    striping: true,
    sampleFreeGb: 11.2,
    sampleTotalGb: 15,
    color: POOL_COLORS[0],
  },
  {
    id: "onedrive",
    name: "OneDrive",
    icon: "/assets/provider-onedrive.svg",
    auth: "OAuth 2.0 PKCE",
    deltaSync: "Graph delta query",
    multipart: "Upload session",
    striping: true,
    sampleFreeGb: 4.1,
    sampleTotalGb: 5,
    color: POOL_COLORS[1],
  },
  {
    id: "dropbox",
    name: "Dropbox",
    icon: "/assets/provider-dropbox.svg",
    auth: "OAuth 2.0 PKCE",
    deltaSync: "list_folder/continue",
    multipart: "Upload session",
    striping: true,
    sampleFreeGb: 1.8,
    sampleTotalGb: 2,
    color: POOL_COLORS[2],
  },
  {
    id: "s3",
    name: "S3 / R2 / B2 / MinIO",
    icon: "/assets/provider-s3.svg",
    auth: "AWS SigV4 (Access + Secret Key)",
    deltaSync: "ListObjectsV2 + prune",
    multipart: ">= 5 MiB Multipart UploadPart",
    striping: true,
    sampleFreeGb: 115.3,
    sampleTotalGb: 148,
    color: POOL_COLORS[3],
  },
];

export type RoutingPolicyId = "most-free" | "round-robin" | "custom-priority";

export interface RoutingPolicySpec {
  id: RoutingPolicyId;
  label: string;
  summary: string;
}

export const ROUTING_POLICIES: RoutingPolicySpec[] = [
  {
    id: "most-free",
    label: "Most Free (Default)",
    summary: "Routes new files to the healthy account with the largest free space while preserving parent-folder affinity.",
  },
  {
    id: "round-robin",
    label: "Round-Robin",
    summary: "Distributes consecutive uploads evenly across healthy accounts in account order.",
  },
  {
    id: "custom-priority",
    label: "Custom Priority",
    summary: "Uses your drag-and-drop account hierarchy on the Drive page (locked while mounted).",
  },
];

export interface CliCommandSpec {
  id: string;
  label: string;
  needsProvider: boolean;
  needsDrive: boolean;
  supportsAutoChunk: boolean;
  description: string;
  build: (opts: { provider: string; drive: string; autoChunk: boolean; passphrase: boolean }) => string;
}

export const CLI_COMMANDS: CliCommandSpec[] = [
  {
    id: "mount",
    label: "mount",
    needsProvider: false,
    needsDrive: true,
    supportsAutoChunk: true,
    description: "Mount your unified cloud pool as a native Windows drive letter via WinFsp.",
    build: ({ drive, autoChunk, passphrase }) =>
      `${passphrase ? '$env:UCLOUD_PASSPHRASE = "your-strong-passphrase"\n' : ""}.\\ucloud-fs.exe mount ${drive}${autoChunk ? " --auto-chunk" : ""}`,
  },
  {
    id: "login",
    label: "login",
    needsProvider: true,
    needsDrive: false,
    supportsAutoChunk: false,
    description: "Authenticate a primary OAuth cloud account (Google Drive, OneDrive, or Dropbox).",
    build: ({ provider, passphrase }) =>
      `${passphrase ? '$env:UCLOUD_PASSPHRASE = "your-strong-passphrase"\n' : ""}.\\ucloud-fs.exe login --provider ${provider}`,
  },
  {
    id: "add-account",
    label: "add-account",
    needsProvider: true,
    needsDrive: false,
    supportsAutoChunk: false,
    description: "Link an additional account or S3-compatible bucket to your existing pool.",
    build: ({ provider, passphrase }) =>
      `${passphrase ? '$env:UCLOUD_PASSPHRASE = "your-strong-passphrase"\n' : ""}.\\ucloud-fs.exe add-account --provider ${provider}`,
  },
  {
    id: "status",
    label: "status",
    needsProvider: false,
    needsDrive: false,
    supportsAutoChunk: false,
    description: "Inspect linked accounts, health state, and free/used pool quotas.",
    build: ({ passphrase }) =>
      `${passphrase ? '$env:UCLOUD_PASSPHRASE = "your-strong-passphrase"\n' : ""}.\\ucloud-fs.exe status`,
  },
  {
    id: "set-credentials",
    label: "set-credentials",
    needsProvider: false,
    needsDrive: false,
    supportsAutoChunk: false,
    description: "Save custom Google OAuth Client ID and Client Secret into your encrypted vault.",
    build: () => `.\\ucloud-fs.exe set-credentials`,
  },
];
