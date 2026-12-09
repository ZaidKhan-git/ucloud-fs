export interface ReleaseAssetInfo {
  name: string;
  size: number | null;
  downloadUrl: string;
  sha256: string | null;
}

export interface LatestReleaseData {
  tagName: string;
  publishedAt: string | null;
  body: string;
  starsCount: number;
  releasePageUrl: string;
  isFallback: boolean;
  desktopGui: ReleaseAssetInfo;
  cli: ReleaseAssetInfo;
}

const REPO = "ZaidKhan-git/ucloud-fs";
const RELEASES_PAGE = `https://github.com/${REPO}/releases`;

export const FALLBACK_RELEASE: LatestReleaseData = {
  tagName: "v3.1.0",
  publishedAt: "2026-12-06T00:00:00Z",
  body: "UcloudFS v3.1.0: Deferred single-shot uploads, 3-stage MutationCoalescer with native batch deletes, split Read/Write MultiTierLimiter with AIMD & PlacementEngine spillover, non-blocking cancellable 5 TB mount with dither loader, and sealed Developer Unlock.",
  starsCount: 0,
  releasePageUrl: RELEASES_PAGE,
  isFallback: true,
  desktopGui: {
    name: "ucloud-fs-desktop.exe",
    size: 18746880,
    downloadUrl: "/downloads/ucloud-fs-desktop.exe",
    sha256: "fee0acc024fe4edb1a5d0a0011427b45405215139c35d4586c93bbf4c740d234",
  },
  cli: {
    name: "ucloud-fs.exe",
    size: 11042816,
    downloadUrl: "/downloads/ucloud-fs.exe",
    sha256: "4598a955dc50458c254fc0516f7d03e597b1658d0f00b95c7e66fc7d884e222b",
  },
};

interface GitHubAsset {
  name: string;
  size: number;
  browser_download_url: string;
  digest?: string | null;
}

function parseShaSums(text: string): Record<string, string> {
  const map: Record<string, string> = {};
  for (const line of text.split(/\r?\n/)) {
    const match = line.trim().match(/^([a-fA-F0-9]{64})\s+\*?(.+)$/);
    if (match) {
      const filename = match[2].trim().split(/[\\/]/).pop() ?? match[2].trim();
      map[filename] = match[1].toLowerCase();
    }
  }
  return map;
}

function normalizeDigest(digest?: string | null): string | null {
  if (!digest) return null;
  return digest.startsWith("sha256:") ? digest.slice(7).toLowerCase() : digest.toLowerCase();
}

export async function getLatestRelease(): Promise<LatestReleaseData> {
  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "ucloud-fs-website",
  };
  if (process.env.GITHUB_TOKEN) {
    headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
  }

  try {
    const [relRes, repoRes] = await Promise.all([
      fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers, cache: "force-cache" }),
      fetch(`https://api.github.com/repos/${REPO}`, { headers, cache: "force-cache" }),
    ]);

    const starsCount = repoRes.ok ? ((await repoRes.json()) as { stargazers_count?: number }).stargazers_count ?? 0 : 0;

    if (!relRes.ok) {
      return { ...FALLBACK_RELEASE, starsCount };
    }

    const rel = (await relRes.json()) as {
      tag_name?: string;
      published_at?: string;
      body?: string;
      html_url?: string;
      assets?: GitHubAsset[];
    };

    const assets = rel.assets ?? [];
    const guiAsset = assets.find((a) => a.name === "ucloud-fs-desktop.exe");
    const cliAsset = assets.find((a) => a.name === "ucloud-fs.exe");

    let shaMap: Record<string, string> = {};
    const needsShaFile = (guiAsset && !guiAsset.digest) || (cliAsset && !cliAsset.digest);
    if (needsShaFile) {
      const sumsAsset = assets.find((a) => a.name === "SHA256SUMS.txt");
      if (sumsAsset) {
        const sumsRes = await fetch(sumsAsset.browser_download_url, { cache: "force-cache" });
        if (sumsRes.ok) {
          shaMap = parseShaSums(await sumsRes.text());
        }
      }
    }

    const isSameHostedTag = rel.tag_name === FALLBACK_RELEASE.tagName;
    return {
      tagName: FALLBACK_RELEASE.tagName,
      publishedAt: isSameHostedTag ? (rel.published_at ?? FALLBACK_RELEASE.publishedAt) : FALLBACK_RELEASE.publishedAt,
      body: isSameHostedTag ? (rel.body ?? FALLBACK_RELEASE.body) : FALLBACK_RELEASE.body,
      starsCount,
      releasePageUrl: rel.html_url ?? RELEASES_PAGE,
      isFallback: !isSameHostedTag,
      desktopGui: FALLBACK_RELEASE.desktopGui,
      cli: FALLBACK_RELEASE.cli,
    };
  } catch {
    return FALLBACK_RELEASE;
  }
}

export function formatBytes(bytes: number | null): string {
  if (!bytes || bytes <= 0) return "Windows x64";
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(1)} MB`;
}
