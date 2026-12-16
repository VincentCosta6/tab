import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { Button, Meter, cx } from "../../design/components";
import { timeUntil } from "../../lib/format";
import { api } from "../../lib/api";
import { useConfig, useHarnesses } from "../../lib/hooks";
import { groupByHarness, liveWindows, remainingPct } from "./limits";
import type { PlanWindow, Tone } from "../../lib/types";
import { HarnessIcon } from "../work/ModelMenu";

const windowLabel: Record<string, string> = {
  five_hour: "5-hour window",
  seven_day: "Weekly",
  seven_day_opus: "Weekly (Opus)",
  seven_day_sonnet: "Weekly (Sonnet)",
};

const labelFor = (w: PlanWindow) => w.label || windowLabel[w.window] || w.window;

export const money = (n: number) => (Number.isInteger(n) ? `$${n}` : n >= 100 ? `$${n.toFixed(0)}` : n >= 10 ? `$${n.toFixed(1)}` : `$${n.toFixed(2)}`);
const tone = (u: number): Tone => (u >= 0.9 ? "danger" : u >= 0.75 ? "warning" : "accent");
export function useUsage() {
  return useQuery({ queryKey: ["usage"], queryFn: api.usageSummary, refetchInterval: 10_000, staleTime: 0 });
}

/** The ring tracks the allowance left on the most constrained plan window. */
export function UsageMeter({ onSettings }: { onSettings: () => void }) {
  const { data: u } = useUsage();
  const { data: config } = useConfig();
  const { data: harnesses = [] } = useHarnesses();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const [tip, setTip] = useState<string | null>(null);
  const toggle = (button: HTMLButtonElement) => {
    trigger.current = button;
    setTip(null);
    setOpen(!open);
  };

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setOpen(false);
      trigger.current?.focus();
      setTip(null);
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", escape);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", escape);
    };
  }, [open]);

  if (!u) return null;
  const groups = groupByHarness(liveWindows(u.windows, Date.now()), harnesses);

  const budget = config?.agent.budget;
  const daily = budget?.daily_usd || null;
  const monthly = budget?.monthly_usd || null;
  const overDaily = daily != null && u.today_usd >= daily;
  const sub = u.billing === "subscription" || groups.length > 0;
  // Only show harnesses that actually have usage (< 100% remaining).
  const activeRows = groups.filter((g) => g.leftPct < 100);
  const showApiSpend = !sub && u.today_usd >= 0.005;

  if (!activeRows.length && !showApiSpend) return null;
  // Leave room for navigation even in the narrow settings sidebar.
  const rings = activeRows.length > 3 ? [...activeRows].sort((a, b) => a.leftPct - b.leftPct).slice(0, 2) : activeRows;
  const extra = activeRows.length - rings.length;

  return (
    <div className={cx("usage", overDaily && "over")} ref={ref} role="group" aria-label="Usage limits and agent spend">
      {rings.map(g => {
        const w = g.tightest;
        const label = labelFor(w);
        const reset = w.resets_at ? `Resets in ${timeUntil(w.resets_at)}` : "Reset time unavailable";
        return <button key={g.agent} className={cx("usage-ring", `tone-${tone(w.utilization!)}`)}
          aria-label={`${g.name} · ${label} · ${g.leftPct}% left · ${reset}. View all limits and spend`}
          aria-expanded={open} onClick={e => toggle(e.currentTarget)}
          onMouseEnter={() => setTip(g.agent)} onMouseLeave={() => setTip(null)}
          onFocus={() => setTip(g.agent)} onBlur={() => setTip(null)}
          onKeyDown={e => { if (e.key === "Escape") setTip(null); }}>
          <svg className="usage-arc" viewBox="0 0 28 28" aria-hidden="true">
            <circle className="usage-track" cx="14" cy="14" r="12" />
            <circle cx="14" cy="14" r="12" pathLength="100" strokeLinecap={g.leftPct ? "round" : "butt"}
              strokeDasharray={`${g.leftPct} 100`} />
          </svg>
          <HarnessIcon harness={g.harness} size={13} />
          {!open && tip === g.agent && <span className="usage-tip" role="tooltip">
            <span><strong>{g.name}</strong> <b>{g.leftPct}% left</b></span>
            <span>{label} · {reset}</span>
          </span>}
        </button>;
      })}
      {extra > 0 && <button className="usage-extra" aria-expanded={open} onClick={e => toggle(e.currentTarget)}
        aria-label={`Show ${extra} more agents and spend`}>+{extra}</button>}
      {showApiSpend && <button className="usage-spend" aria-expanded={open} onClick={e => toggle(e.currentTarget)}
        aria-label={`Spent ${money(u.today_usd)} today. View agent spend`}>{money(u.today_usd)} today</button>}

      {open && (
        <div className="usage-pop">
          {groups.length > 0 && (
            <div className="usage-section">
              <div className="usage-pop-head">
                <strong>Plan limits</strong>
              </div>
              {groups.map((g) => (
                <div key={g.agent} className="usage-harness">
                  <div className="usage-harness-head">
                    <HarnessIcon harness={g.harness} size={13} />
                    <span>{g.name}</span>
                  </div>
                  {g.windows.map((w) => (
                    <div key={`${w.agent}:${w.window}`} className="usage-window">
                      <div className="usage-window-head">
                        <span>{labelFor(w)}</span>
                        <span className={`text-${tone(w.utilization!)}`}>{remainingPct(w.utilization!)}% left</span>
                      </div>
                      <Meter value={w.utilization! * 100} max={100} tone={tone(w.utilization!)} />
                      {w.resets_at && <span className="subtle">Resets in {timeUntil(w.resets_at)}</span>}
                    </div>
                  ))}
                </div>
              ))}
            </div>
          )}

          <div className="usage-section">
            <div className="usage-pop-head">
              <strong>Agent spend</strong>
              <span className="subtle">{sub ? "Shown as API-equivalent cost" : u.billing === "api" ? "Billed to your API key" : ""}</span>
            </div>
            <div className="usage-stats">
              <div><span className="usage-big">{money(u.today_usd)}</span><span className="subtle">today{daily ? ` of ${money(daily)}` : ""}</span></div>
              <div><span className="usage-big">{money(u.month_usd)}</span><span className="subtle">this month{monthly ? ` of ${money(monthly)}` : ""}</span></div>
            </div>
            {daily ? <Meter value={Math.min(u.today_usd, daily)} max={daily} tone={overDaily ? "danger" : u.today_usd / daily > 0.8 ? "warning" : "accent"} /> : null}
            <div className="usage-split subtle">
              Chats {money(u.today_agent_usd)} over {u.today_turns} turn{u.today_turns === 1 ? "" : "s"} · Queue reading {money(u.today_ranker_usd)} · {(u.today_tokens / 1000).toFixed(0)}k tokens
            </div>
          </div>

          <Button size="sm" variant="ghost" icon="settings" onClick={() => { setOpen(false); onSettings(); }}>Set limits</Button>
        </div>
      )}
    </div>
  );
}
