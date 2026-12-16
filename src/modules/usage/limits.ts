import type { AgentKind, Harness, PlanWindow } from "../../lib/types";

export const remainingPct = (u: number) => Math.max(0, Math.min(100, Math.round((1 - u) * 100)));

/** Plan windows that haven't reset yet. */
export function liveWindows(ws: PlanWindow[], now: number) {
  return ws.filter((w) => w.utilization != null && (!w.resets_at || new Date(w.resets_at).getTime() > now));
}

interface HarnessUsage {
  agent: AgentKind;
  harness: Harness | undefined;
  name: string;
  windows: PlanWindow[];
  tightest: PlanWindow;
  leftPct: number;
}

export function groupByHarness(windows: PlanWindow[], harnesses: Harness[]): HarnessUsage[] {
  const byAgent = new Map<AgentKind, PlanWindow[]>();
  for (const w of windows) {
    const list = byAgent.get(w.agent) ?? [];
    list.push(w);
    byAgent.set(w.agent, list);
  }
  const order = new Map<string, number>(harnesses.map((h, i) => [h.id, i]));
  const harnessById = new Map<string, Harness>(harnesses.map((h) => [h.id, h]));
  return [...byAgent.entries()]
    .sort(([a], [b]) => (order.get(a) ?? 999) - (order.get(b) ?? 999) || a.localeCompare(b))
    .map(([agent, ws]) => {
      const tightest = ws.reduce((a, b) => {
        if (b.utilization! !== a.utilization!) return b.utilization! > a.utilization! ? b : a;
        const ta = a.resets_at ? new Date(a.resets_at).getTime() : Infinity;
        const tb = b.resets_at ? new Date(b.resets_at).getTime() : Infinity;
        return tb < ta ? b : a;
      });
      const harness = harnessById.get(agent);
      return {
        agent,
        harness,
        name: harness?.name ?? agent,
        windows: ws,
        tightest,
        leftPct: remainingPct(tightest.utilization!),
      };
    });
}
