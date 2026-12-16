export type PullRef = { repo: string; number: number; url: string };

export function parsePullUrl(url?: string | null): PullRef | null {
  const m = url?.match(/^https?:\/\/(?:www\.)?github\.com\/([\w.-]+\/[\w.-]+)\/pull\/([1-9]\d*)(?=[/?#]|$)/i);
  if (!m || !Number.isSafeInteger(Number(m[2])) || m[1].split("/").some(part => part === "." || part === "..")) return null;
  return { repo: m[1], number: Number(m[2]), url: `https://github.com/${m[1]}/pull/${m[2]}` };
}

export function uniquePulls(urls: (string | null | undefined)[]) {
  const found = new Map<string, PullRef>();
  for (const url of urls) {
    const pull = parsePullUrl(url);
    if (!pull) continue;
    const key = pull.url.toLowerCase();
    if (!found.has(key)) found.set(key, pull);
  }
  return [...found.values()];
}

/** A merge is final. Context can learn about it before the preview cache
 * refreshes. Never hide a closed, unmerged PR or a PR with unknown state. */
export function isMergedPull(preview?: { pull?: { state: string }; status?: { tone: string } | null }, status?: { tone: string }) {
  return preview?.pull?.state === "merged" || preview?.status?.tone === "merged" || status?.tone === "merged";
}
