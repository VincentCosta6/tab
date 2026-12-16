import type { AgentActivity, ContextStatus, ItemWorkflowStatus, QueueItem, Urgency } from "../../lib/types";
import { afterBlockers } from "./followups.ts";

export const lanes = ["attention", "running", "resume"] as const;
export type Lane = typeof lanes[number];
export type QueueGroupKind = Lane | Urgency;
export interface QueueGroup {
  kind: QueueGroupKind | null;
  items: QueueItem[];
}

export interface Progress {
  lane: Lane;
  at: string;
  pinned: boolean;
}

/** One place for each open thread. A pending decision outranks background work,
 * even when it comes from a different workflow or a linked review. */
export function progressFor(
  item: QueueItem, agent: AgentActivity | undefined, workflow: ItemWorkflowStatus | undefined,
  context: ContextStatus[] | undefined, unread: boolean, pinned: boolean,
): Progress | undefined {
  if (item.state !== "open") return;
  const state = workflow?.state;
  const status = agent?.status;
  let lane: Lane;
  if (state === "waiting_for_you" || state === "failed" || status === "needs_input" || status === "failed"
    || unread || context?.some(c => c.waiting_on === "you")
    || item.kind === "agent.needs_input" || item.kind === "agent.needs_review") lane = "attention";
  else if (state === "running" || state === "waiting_on_agent" || status === "working" || status === "monitoring") lane = "running";
  else if (pinned || agent || state === "held_back") lane = "resume";
  else return;
  const updated = agent?.updated_at ?? "";
  const at = workflow && workflow.at > updated ? workflow.at : updated || item.occurred_at;
  return { lane, at, pinned };
}

/** Keep priority ranking for the inbox. Order ongoing work by last activity,
 * then respect task dependencies within each section. */
export function groupQueue(top: QueueItem[], progress: ReadonlyMap<string, Progress>): QueueGroup[] {
  const out: QueueGroup[] = [];
  const urgency: Urgency[] = ["now", "today", "this_week", "whenever"];
  for (const kind of [...lanes, ...urgency]) {
    const items = top.filter(i => (progress.get(i.id)?.lane ?? i.ranking?.urgency ?? "today") === kind);
    if (!items.length) continue;
    if (progress.has(items[0].id)) items.sort((a, b) => {
      const x = progress.get(a.id)!;
      const y = progress.get(b.id)!;
      return Number(y.pinned) - Number(x.pinned) || y.at.localeCompare(x.at);
    });
    out.push({ kind, items: afterBlockers(items) });
  }
  return out;
}
