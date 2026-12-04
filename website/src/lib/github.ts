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
  tagName: "v3.0.4",
  publishedAt: null,
  body: "Visit GitHub Releases for the latest Windows x64 binaries and full release notes.",
  starsCount: 0,
  releasePageUrl: RELEASES_PAGE,
  isFallback: true,
  desktopGui: {
    name: "ucloud-fs-desktop.exe",
    size: 17528320,
    downloadUrl: "/downloads/ucloud-fs-desktop.exe",
    sha256: "96ff0b1964d7192f8b71236fe4702741cc4842800b458259a2d6672300dddf78",
  },
  cli: {
    name: "ucloud-fs.exe",
    size: 9787392,
    downloadUrl: "/downloads/ucloud-fs.exe",
    sha256: "5027f8d50f4b85428bb40ab59df0cda216a31b5a272d3f066d0d4799acaec8b7",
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

    return {
      tagName: rel.tag_name ?? FALLBACK_RELEASE.tagName,
      publishedAt: rel.published_at ?? null,
      body: rel.body ?? FALLBACK_RELEASE.body,
      starsCount,
      releasePageUrl: rel.html_url ?? RELEASES_PAGE,
      isFallback: false,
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
