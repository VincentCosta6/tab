import type { AgentActivity, ContextStatus, MyPull, ProjectRepo, QueueItem, Status } from "../../lib/types";
import { parsePullUrl } from "../github/pulls";
import { linkStatus } from "../github/preview";
import { taskStatus, unread } from "../work/taskStatus";

export interface ProjectPull {
  key: string;
  repo: string;
  number: number;
  title: string;
  item?: QueueItem;
  status: Status;
  needsYou: boolean;
}

// Several threads can point to the same PR. Give direct review requests a
// single row and retain their task, even when GitHub supplies a newer title.
export function projectPulls(items: QueueItem[], context: Map<string, ContextStatus[]>, repos: ProjectRepo[], mine: MyPull[]) {
  const byId = new Map<string, ProjectPull>();
  const finished = new Set<string>();
  const keyOf = (repo: string, number: number) => repo.toLowerCase() + "#" + number;
  for (const item of items) {
    const direct = parsePullUrl(item.url);
    if (direct) {
      const key = keyOf(direct.repo, direct.number);
      const review = item.kind === "github.review_requested" || item.kind === "agent.needs_review";
      const failure = item.kind === "github.ci_failed";
      if (!byId.has(key) || review || (failure && !byId.get(key)?.needsYou)) byId.set(key, {
        key, ...direct, title: item.title, item, needsYou: review || failure,
        status: review ? { label: "Review requested", tone: "warning" }
          : failure ? { label: "CI failing", tone: "danger" } : { label: "Open", tone: "neutral" },
      });
    }
    for (const c of context.get(item.id) ?? []) {
      const pull = parsePullUrl(c.url);
      if (!pull) continue;
      const key = keyOf(pull.repo, pull.number);
      if (c.finished) { finished.add(key); continue; }
      const prev = byId.get(key);
      if (!prev?.needsYou || c.waiting_on === "you") byId.set(key, {
        key, ...pull, title: c.title || prev?.title || item.title, item: prev?.item ?? item,
        status: { label: c.label, tone: c.tone }, needsYou: c.waiting_on === "you",
      });
    }
  }
  const registered = new Set(repos.map(({ repo }) => repo.trim().toLowerCase()
    .replace(/^(?:https?:\/\/(?:www\.)?github\.com\/|git@github\.com:)/, "").replace(/\/+$/, "").replace(/\.git$/, "")));
  for (const pull of mine) {
    const { repo, number, summary } = pull;
    const key = keyOf(repo, number);
    const prev = byId.get(key);
    if (!prev && !registered.has(repo.toLowerCase())) continue;
    if (summary.state === "closed" || summary.state === "merged") { finished.add(key); continue; }
    const status = linkStatus(summary) ?? prev?.status ?? { label: "Open", tone: "neutral" };
    byId.set(key, { key, repo, number, title: summary.title, item: prev?.item, status,
      needsYou: !!prev?.needsYou || status.tone === "danger" || !!summary.open_threads });
  }
  return [...byId.values()].filter((p) => !finished.has(p.key)).sort((a, b) => Number(b.needsYou) - Number(a.needsYou));
}

export function workState(item: QueueItem, agent: AgentActivity | undefined, context: ContextStatus[], seen: Record<string, string>) {
  const status = taskStatus(agent, context, unread(agent, seen));
  const request = context.find((c) => c.waiting_on === "you" && !parsePullUrl(c.url));
  const working = agent?.status === "working" || agent?.status === "monitoring";
  const awaitingReply = agent?.status === "needs_input" || (!agent && item.kind === "agent.needs_input");
  const needsInput = awaitingReply || agent?.status === "failed" || status?.kind === "ready";
  const ready = !agent && item.kind === "agent.needs_review";
  const blocked = !!item.blocked_by?.length;
  const urgent = item.ranking?.urgency === "now" && !working && !blocked;
  const attention = needsInput || ready || !!request || urgent;
  const look: Status = awaitingReply ? { label: "Needs you", tone: "warning" }
    : needsInput && status ? status : request ? { label: request.label, tone: request.tone }
    : ready ? { label: "Ready for review", tone: "accent" } : status ??
    (blocked ? { label: "Blocked", tone: "neutral" } : urgent ? { label: "Urgent", tone: "warning" } : { label: "Open", tone: "neutral" });
  return { item, agent, working, attention, needsInput, awaitingReply, look };
}
