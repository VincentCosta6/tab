import { editing, modalOpen } from "../../design/keyboard";
import { flushSync } from "react-dom";
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Badge, Button, EmptyState, TextInput, cx } from "../../design/components";
import { Brand, SourceGlyph, hasBrand } from "../../design/brands";
import { FlapTitle } from "../../design/FlapTitle";
import { Icon } from "../../design/icons";
import { useApp } from "../../lib/app-context";
import { timeAgo, timeUntil } from "../../lib/format";
import { useAgentActivity, useItems, useWorkflowActivity } from "../../lib/hooks";
import { SessionPill, StatusPill, sessionLook } from "./SessionPill";
import { taskStatus, unread, useContextStatus, useMarkSeen, useSeen, type TaskStatus } from "./taskStatus";
import { setHere, takePendingDone } from "../../lib/nav";
import { keys } from "../../lib/query";
import type { AgentActivity, ItemState, ItemWorkflowStatus, QueueItem } from "../../lib/types";
import { WorkflowPill } from "./WorkflowStatus";
import { takePendingOpen } from "./Chat";
import { ItemPane } from "./ItemPane";
import { NewChat } from "./NewChat";
import { ProjectDot, ProjectPicker, useRememberedProject } from "./Projects";
import { SuggestionChip } from "./Routing";
import { SidebarContent, WorkAction } from "../shell/Sidebar";
import { SnoozeMenu, snoozeOptions } from "./SnoozeMenu";
import { ScoreBreakdown } from "./ScoreBreakdown";
import { api } from "../../lib/api";
import { actOnItem, type ItemAction } from "./optimistic";
import { nest } from "./followups";
import { groupQueue, lanes, progressFor, type Progress, type Lane, type QueueGroupKind } from "./queueGroups";
import { isStackId, stack, type Stack } from "./stacks";
import { StackPane, plural } from "./StackPane";

const groupHeading: Record<QueueGroupKind, string> = {
  attention: "Needs you",
  running: "Running",
  resume: "Resume",
  now: "Now",
  today: "Today",
  this_week: "This week",
  whenever: "Whenever",
};
const NEW = "__new__";
const viewLabel: Record<ItemState, string> = { open: "Queue", snoozed: "Snoozed", done: "Done" };
const appIcon = (icon: string) => (hasBrand(icon) ? <Brand name={icon} size={12} /> : <Icon name={icon} size={12} />);
type Leaving = "done" | "away";
/** A row animating out, kept drawn after the optimistic update drops it from the list. */
type Ghost = { kind: Leaving; item: QueueItem; after: string | null; progress?: Progress };
const PINS = "tab.queuePins";
const OPEN_FOLLOWUPS_KEY = "tab.openFollowups";
/** Queue rows drawn at a time. */
const PAGE = 150;

export function WorkTab() {
  const { apps, kind } = useApp();
  const qc = useQueryClient();
  const [view, setView] = useState<ItemState>("open");
  const [app, setApp] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const { data: all = [], isSuccess: loaded, isPlaceholderData } = useItems(view, query);
  // "All projects" (null) or one project; remembered across launches.
  const [project, setProject] = useRememberedProject("tab.queueProject");
  const items = useMemo(() => (project ? all.filter((i) => i.project_id === project) : all), [all, project]);
  const action = useContext(WorkAction);
  const [selected, setSelected] = useState<string | null>(action?.type === "new" ? NEW : null);
  // Rows animating out after Done, Snooze or Reopen: still drawn, no longer selectable.
  const [leaving, setLeaving] = useState<ReadonlyMap<string, Ghost>>(() => new Map());
  // The item that opened because the one before it was closed; it rises in.
  const [arrived, setArrived] = useState<string | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  useEffect(() => {
    if (!action) return;
    if (action.type === "search") {
      setSearchOpen(true);
      searchRef.current?.focus();
    } else {
      setSelected(NEW);
      document.querySelector<HTMLTextAreaElement>(".work-pane .new-chat textarea")?.focus();
    }
    action.handled();
  }, [action]);

  const counts = useMemo(() => {
    const c: Record<string, number> = {};
    for (const i of items) c[i.kind.split(".")[0]] = (c[i.kind.split(".")[0]] ?? 0) + 1;
    return c;
  }, [items]);

  const activity = useAgentActivity();
  const workflows = useWorkflowActivity();
  const seen = useSeen();
  const [pinned, setPinned] = useState<Set<string>>(() => {
    try { return new Set(JSON.parse(localStorage.getItem(PINS) ?? "[]")); }
    catch { return new Set(); }
  });
  const togglePin = (id: string) => setPinned(current => {
    const next = new Set(current);
    if (!next.delete(id)) next.add(id);
    return next;
  });
  useEffect(() => {
    try { localStorage.setItem(PINS, JSON.stringify([...pinned])); } catch { /* session only */ }
  }, [pinned]);
  const [focus, setFocus] = useState<Lane | null>(null);
  const scoped = useMemo(() => (app ? items.filter((i) => i.kind.startsWith(`${app}.`)) : items), [items, app]);
  const contextStatus = useContextStatus(scoped.filter(i => activity.has(i.id) || pinned.has(i.id)).map(i => i.id));
  const { progress, totals } = useMemo(() => {
    const progress = new Map<string, Progress>();
    const totals = { attention: 0, running: 0, resume: 0 };
    for (const i of scoped) {
      const agent = activity.get(i.id);
      const p = progressFor(i, agent, workflows.get(i.id), contextStatus.get(i.id), unread(agent, seen), pinned.has(i.id));
      if (p) { progress.set(i.id, p); totals[p.lane]++; }
    }
    // During the exit animation the backend may already have dropped the activity.
    for (const [id, ghost] of leaving) if (ghost.progress) progress.set(id, ghost.progress);
    return { progress, totals };
  }, [scoped, activity, workflows, contextStatus, seen, pinned, leaving]);
  const lane = view === "open" ? focus : null;
  const visible = useMemo(() => lane ? scoped.filter(i => progress.get(i.id)?.lane === lane) : scoped, [scoped, progress, lane]);
  const live = useMemo(() => (leaving.size ? visible.filter((i) => !leaving.has(i.id)) : visible), [visible, leaving]);
  // What's drawn: the list, with leaving rows put back where they were.
  const drawn = useMemo(() => {
    if (!leaving.size) return visible;
    const out = [...visible];
    for (const [id, g] of leaving) {
      if (out.some((i) => i.id === id)) continue;
      out.splice(g.after ? out.findIndex((i) => i.id === g.after) + 1 : 0, 0, g.item);
    }
    return out;
  }, [visible, leaving]);
  // Active children have their own rows. An approval can't hide inside
  // an unrelated parent's folded follow-ups or a stack.
  const nested = view === "open" && !query.trim() && !lane;
  const { top: threads, children } = useMemo(() => nested
    ? nest(drawn, id => progress.has(id)) : { top: drawn, children: new Map<string, QueueItem[]>() }, [drawn, nested, progress]);
  const { top, stacks } = useMemo(
    () => nested ? stack(threads, k => !!kind(k).stack, i => progress.has(i.id))
      : { top: threads, stacks: new Map<string, Stack>() },
    [threads, nested, kind, progress],
  );
  // Each stack, and each of its members, to the stack's lead row.
  const leadOf = useMemo(() => {
    const m = new Map<string, string>();
    for (const [lead, st] of stacks) for (const k of [st.id, ...st.items.map((i) => i.id)]) m.set(k, lead);
    return m;
  }, [stacks]);
  const openStack = isStackId(selected) ? [...stacks.values()].find((st) => st.id === selected) : undefined;
  const grouped = useMemo(() => nested || lane ? groupQueue(top, progress) : [{ kind: null, items: top }], [top, nested, lane, progress]);
  // As a reply is read or a run finishes, keep the open pane in place.
  // A link in the filter bar follows its move to the new section.
  const currentLane = selected ? progress.get(selected)?.lane : undefined;
  const inList = !!selected && visible.some(i => i.id === selected);
  useEffect(() => {
    if (selected && inList) document.getElementById(`row-${selected}`)?.scrollIntoView({ block: "nearest" });
  }, [selected, inList, currentLane, lane]);
  // Keep an explicit route back when following a source outside the current queue filter.
  const [trail, setTrail] = useState<{ from: string; to: string; title: string }[]>([]);
  const previous = trail[trail.length - 1];
  useEffect(() => {
    if (previous && selected !== previous.to) setTrail([]);
  }, [previous, selected]);
  const titles = useMemo(() => new Map(all.map((i) => [i.id, i.title])), [all]);
  const [openFollowups, setOpenFollowups] = useState<ReadonlySet<string>>(() => {
    try {
      return new Set(JSON.parse(localStorage.getItem(OPEN_FOLLOWUPS_KEY) ?? "[]"));
    } catch {
      return new Set();
    }
  });
  const toggleFollowups = (id: string) => setOpenFollowups((s) => {
    const n = new Set(s);
    if (!n.delete(id)) n.add(id);
    try {
      localStorage.setItem(OPEN_FOLLOWUPS_KEY, JSON.stringify([...n]));
    } catch {
      /* private mode: it just isn't remembered */
    }
    return n;
  });
  // The open item's parents unfold, so it's never hidden.
  const unfolded = useMemo(() => {
    const out = new Set(openFollowups);
    const byId = new Map(drawn.map((i) => [i.id, i]));
    let root = byId.get(selected ?? "");
    while (root?.parent_id && !progress.has(root.id) && byId.has(root.parent_id)) {
      out.add(root.parent_id);
      root = byId.get(root.parent_id);
    }
    const lead = root && !isStackId(selected) ? leadOf.get(root.id) : undefined;
    if (lead) out.add(stacks.get(lead)!.id);
    return out;
  }, [openFollowups, drawn, selected, leadOf, stacks, progress]);
  // Rows in the order they're drawn, for the arrow keys.
  const shown = useMemo(() => {
    const out: string[] = [];
    const add = (i: QueueItem) => {
      if (!leaving.has(i.id)) out.push(i.id);
      if (unfolded.has(i.id)) children.get(i.id)?.forEach(add);
    };
    for (const g of grouped) for (const i of g.items) {
      const st = stacks.get(i.id);
      if (!st) add(i);
      else if (!st.items.every((m) => leaving.has(m.id))) {
        out.push(st.id);
        if (unfolded.has(st.id)) st.items.forEach(add);
      }
    }
    return out;
  }, [grouped, children, stacks, unfolded, leaving]);
  useEffect(() => setHere({ itemId: selected === NEW || isStackId(selected) ? null : selected }), [selected]);

  // Draw the queue a page at a time: every row costs DOM, and a queue of
  // thousands kept the webview at over a gigabyte. More rows draw as the list
  // nears its end, and always enough to include the open item.
  const [limit, setLimit] = useState(PAGE);
  const tops = useMemo(() => grouped.flatMap((g) => g.items), [grouped]);
  const drawnTops = useMemo(() => {
    const byId = new Map(drawn.map((i) => [i.id, i]));
    let root = byId.get(selected ?? "");
    while (root?.parent_id && !progress.has(root.id) && byId.has(root.parent_id)) root = byId.get(root.parent_id);
    const lead = byId.get(leadOf.get(root?.id ?? selected ?? "") ?? "");
    const target = lead ?? root;
    const at = target ? tops.indexOf(target) : -1;
    return new Set(tops.slice(0, Math.max(limit, at + 1)).map((i) => i.id));
  }, [tops, drawn, selected, limit, leadOf, progress]);
  const more = tops.length - drawnTops.size;
  const moreRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = moreRef.current;
    if (!el) return;
    const io = new IntersectionObserver((es) => es.some((e) => e.isIntersecting) && setLimit((l) => l + PAGE), { root: el.parentElement, rootMargin: "600px 0px" });
    io.observe(el);
    return () => io.disconnect();
  }, [more > 0, drawnTops]);

  // A new filter or search keeps the open item while it's still in the list,
  // so typing doesn't rebuild the right pane; once the results leave it out,
  // the top result opens. Otherwise the selection sticks, so opening a
  // related (or done) item from the pane stays put.
  const filterKey = `${view}|${lane ?? ""}|${app ?? ""}|${query}|${project ?? ""}`;
  const recheck = useRef<string | null>(null);
  const opening = useRef<string | null>(null);
  useEffect(() => {
    recheck.current = filterKey;
  }, [filterKey]);
  useEffect(() => {
    if (isPlaceholderData || !loaded) return;
    // A deep link may point outside the current queue (or its restored cache).
    // The explicit choice wins over auto-selection during a filter reset.
    if (opening.current) {
      const id = opening.current;
      opening.current = recheck.current = null;
      setSelected(id);
      return;
    }
    if (recheck.current === null) return;
    recheck.current = null;
    setSelected((s) => {
      if (s === NEW || (s && live.some((i) => i.id === s)) || (isStackId(s) && leadOf.has(s))) return s;
      return shown[0] ?? live[0]?.id ?? null;
    });
  }, [filterKey, live, leadOf, shown, isPlaceholderData, loaded, selected]);
  // A chat started elsewhere (e.g. "Set up with assistant" in Connections).
  useEffect(() => {
    const open = () => {
      const id = takePendingOpen();
      if (!id) return;
      setView("open");
      setFocus(null);
      setApp(null);
      setQuery("");
      opening.current = id;
      setSelected(id);
      qc.invalidateQueries({ queryKey: keys.allItems });
    };
    open();
    window.addEventListener("tab:open-item", open);
    return () => window.removeEventListener("tab:open-item", open);
  }, [qc]);
  useEffect(() => {
    if (!selected && (shown.length || live.length)) setSelected((current) => current ?? shown[0] ?? live[0].id);
  }, [live, shown, selected]);

  const move = useCallback(
    (delta: number) => {
      const idx = shown.indexOf(selected ?? "");
      const next = shown[Math.max(0, Math.min(shown.length - 1, idx + delta))];
      if (next) {
        setSelected(next);
        document.getElementById(`row-${next}`)?.scrollIntoView({ block: "nearest" });
      }
    },
    [shown, selected],
  );

  /**
   * After acting on an item, select another so triage keeps flowing. Done
   * jumps to the top of the queue, or a new chat once the queue is empty;
   * other actions (snooze, reopen) step to the neighbouring row.
   */
  const advance = useCallback(
    (id: string, done = false) => {
      if (id !== selected) return;
      let next: string | null;
      if (done) next = shown.find((x) => x !== id) ?? NEW;
      else {
        const idx = shown.indexOf(id);
        next = (idx >= 0 ? (shown[idx + 1] ?? shown[idx - 1]) : shown.find((x) => x !== id)) ?? null;
      }
      setSelected(next);
      setArrived(next);
      if (next && next !== NEW) document.getElementById(`row-${next}`)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    },
    [shown, selected],
  );

  const dropGhost = useCallback((id: string) => setLeaving((m) => {
    if (!m.has(id)) return m;
    const n = new Map(m);
    n.delete(id);
    return n;
  }), []);

  // Optimistic: the next item opens and the row animates out right away; the
  // engine event confirms. If Done is called off (a guard the person
  // declines) the row comes back.
  const act = useCallback(
    async (item: QueueItem, action: ItemAction) => {
      if (leaving.has(item.id)) return;
      const done = action === "done";
      const idx = visible.findIndex((i) => i.id === item.id);
      setLeaving((m) => new Map(m).set(item.id, { kind: done ? "done" : "away", item, after: idx > 0 ? visible[idx - 1].id : null, progress: progress.get(item.id) }));
      advance(item.id, done);
      const anim = animateOut(item.id, done);
      const ok = await actOnItem(qc, item, action).catch((e) => (console.warn("item action failed", e), false));
      if (!ok) {
        document.getElementById(`row-${item.id}`)?.getAnimations().forEach((a) => a.cancel());
        dropGhost(item.id);
        setSelected(item.id);
        return;
      }
      if (done) setPinned(current => {
        if (!current.has(item.id)) return current;
        const next = new Set(current);
        next.delete(item.id);
        return next;
      });
      await anim;
      dropGhost(item.id);
    },
    [advance, dropGhost, leaving, visible, qc, progress],
  );

  // A whole stack at once: the row folds away like one item's, then each
  // member goes the usual way. Done steps on to the next row.
  const actOnStack = useCallback(
    async (st: Stack, action: ItemAction) => {
      if (st.id === selected) {
        const rest = shown.filter((id) => id !== st.id && !st.items.some((m) => m.id === id));
        const idx = shown.indexOf(st.id);
        const next = rest.find((id) => shown.indexOf(id) > idx) ?? rest[rest.length - 1] ?? (action === "done" ? NEW : null);
        setSelected(next);
        if (next && next !== NEW) document.getElementById(`row-${next}`)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
      }
      void animateOut(st.id, action === "done");
      await Promise.all(st.items.map((m) => act(m, action)));
      // Some stayed (a Done called off): show the row again.
      document.getElementById(`row-${st.id}`)?.getAnimations().forEach((a) => a.cancel());
    },
    [act, selected, shown],
  );

  // Closed from somewhere else (a merged PR's "Close task"): select it, so
  // closing it opens the next one, then close it like the Done button.
  const [closing, setClosing] = useState<string | null>(() => takePendingDone());
  // A row opened by a click focuses its chat box; j/k leave focus in the queue.
  const [clicked, setClicked] = useState({ id: "", n: 0 });
  useEffect(() => {
    const on = () => setClosing(takePendingDone());
    window.addEventListener("tab:done-item", on);
    return () => window.removeEventListener("tab:done-item", on);
  }, []);
  useEffect(() => {
    if (!closing || !loaded) return;
    const item = live.find((i) => i.id === closing);
    if (item && selected !== closing) return setSelected(closing);
    setClosing(null);
    if (item) void act(item, "done");
    else void api.itemDetail(closing).then((d) => d?.item && actOnItem(qc, d.item, "done")).catch((e) => console.warn("item action failed", e));
  }, [closing, loaded, live, selected, act, qc]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const typing = editing(e.target);
      // Unless the box has a use for it (the composer's Esc Esc).
      if (e.key === "Escape" && typing && !e.defaultPrevented) (e.target as HTMLElement).blur();
      if (typing || document.querySelector(".rv-takeover") || e.metaKey || e.ctrlKey || e.defaultPrevented || e.altKey || e.isComposing ||
          modalOpen() || document.querySelector('[role="menu"]')) return;
      if (e.key === "j" || e.key === "ArrowDown") (e.preventDefault(), move(1));
      if (e.key === "k" || e.key === "ArrowUp") (e.preventDefault(), move(-1));
      if (e.key === "n") (e.preventDefault(), setSelected(NEW));
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [move]);

  // Opening a chat reads its latest reply.
  const openId = selected && selected !== NEW && !isStackId(selected) ? selected : null;
  useMarkSeen(openId, openId ? activity.get(openId) : undefined);
  const stackRow = (st: Stack): React.ReactNode => {
    const open = unfolded.has(st.id);
    return (
      <div key={st.id} className="thread has-kids stack" style={{ "--depth": 0 } as React.CSSProperties}>
        <StackRow stack={st} selected={st.id === selected} onSelect={() => setSelected(st.id)} onAct={(a) => actOnStack(st, a)} />
        {!open ? (
          <button className="thread-more" aria-expanded={false} onClick={() => toggleFollowups(st.id)}>
            Show {st.items.length}
          </button>
        ) : (
          <div className="thread-kids">
            {st.items.map((k) => row(k, 1))}
            <button className="thread-fold" aria-expanded title="Fold the stack" aria-label="Fold the stack" onClick={() => toggleFollowups(st.id)} />
          </div>
        )}
      </div>
    );
  };
  const row = (i: QueueItem, depth = 0): React.ReactNode => {
    const st = depth === 0 ? stacks.get(i.id) : undefined;
    if (st) return stackRow(st);
    const kids = children.get(i.id);
    const open = unfolded.has(i.id);
    const waiting = (i.blocked_by ?? []).map((b) => titles.get(b) ?? "another task");
    const tracking = progress.get(i.id);
    return (
      <div key={i.id} className={cx("thread", kids && "has-kids")} style={{ "--depth": depth } as React.CSSProperties}>
        <QueueRow item={i} agent={activity.get(i.id)} workflow={workflows.get(i.id)} status={taskStatus(activity.get(i.id), contextStatus.get(i.id), unread(activity.get(i.id), seen))} waiting={waiting} hideProject={!!project}
          progress={tracking} onPin={view === "open" ? () => togglePin(i.id) : undefined}
          parent={i.parent_id && !depth ? titles.get(i.parent_id) : undefined} selected={i.id === selected} leaving={leaving.get(i.id)?.kind} onSelect={() => (setClicked((c) => ({ id: i.id, n: c.n + 1 })), setSelected(i.id))} onAct={(a) => act(i, a)} />
        {kids && !open && (
          <button className="thread-more" aria-expanded={false} onClick={() => toggleFollowups(i.id)}>
            {kids.length} follow-up{kids.length === 1 ? "" : "s"}
            {kids.some((k) => k.blocked_by?.length) && <span className="followups-ready">· {kids.filter((k) => !k.blocked_by?.length).length} ready</span>}
          </button>
        )}
        {kids && open && (
          <div className="thread-kids">
            {kids.map((k) => row(k, depth + 1))}
            <button className="thread-fold" aria-expanded title="Hide follow-ups" aria-label="Hide follow-ups" onClick={() => toggleFollowups(i.id)} />
          </div>
        )}
      </div>
    );
  };

  const searching = searchOpen || !!query;
  const sourceApp = apps.find((a) => a.id === app);
  const toolbar = (
    <div className="queue-bar">
      {searching ? (
        <span className="queue-search">
          <TextInput ref={searchRef} icon="search" autoFocus aria-label="Search queue" placeholder="Search queue" value={query} onChange={(e) => setQuery(e.target.value)}
            onBlur={() => !query && setSearchOpen(false)}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return;
              if (e.key === "Escape") { setQuery(""); setSearchOpen(false); }
              if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                e.preventDefault();
                move(e.key === "ArrowDown" ? 1 : -1);
              }
              if (e.key === "Enter" && selected) document.getElementById(`row-${selected}`)?.click();
            }} />
          <button className="icon-btn" title="Close search" aria-label="Close search" onMouseDown={(e) => e.preventDefault()} onClick={() => (setQuery(""), setSearchOpen(false))}>
            <Icon name="x" size={13} />
          </button>
        </span>
      ) : (
        <>
          <ProjectPicker value={project} onChange={setProject} none="All projects" compact />
          <span className="queue-bar-gap" />
          <BarMenu
            compact={!sourceApp}
            label={sourceApp ? <>{appIcon(sourceApp.icon)} <span className="source-filter-name">{sourceApp.label}</span></> : <Icon name="filter" size={14} />}
            title="Filter by source" align="right"
            value={app}
            onChange={setApp}
            options={[
              { value: null, label: "All sources", count: items.length },
              ...apps.filter((a) => counts[a.id]).map((a) => ({ value: a.id, label: a.label, icon: appIcon(a.icon), count: counts[a.id] })),
            ]}
          />
          <button className="icon-btn" title="Search  /" aria-label="Search" onClick={() => setSearchOpen(true)}>
            <Icon name="search" size={14} />
          </button>
        </>
      )}
      <BarMenu<ItemState | Lane>
        label={lane ? groupHeading[lane] : viewLabel[view]}
        title="Queue view"
        align="right"
        value={lane ?? view}
        onChange={v => {
          const filter = v === "open" || v === "snoozed" || v === "done" ? null : v;
          setView(v === "snoozed" || v === "done" ? v : "open");
          setFocus(filter);
          setLimit(PAGE);
        }}
        options={[
          { value: "open", label: "Queue", count: view === "open" ? scoped.length : undefined },
          ...lanes.map(key => ({ value: key, label: groupHeading[key], count: view === "open" ? totals[key] : undefined })),
          { value: "snoozed", label: "Snoozed" },
          { value: "done", label: "Done" },
        ]}
      />
    </div>
  );

  return (
    <div className="work">
      <SidebarContent>
        <section className="queue">
          {toolbar}
          {lane && currentLane && lane !== currentLane && (
            <button className="queue-moved" onClick={() => setFocus(currentLane)}>
              Current item moved to {groupHeading[currentLane]} <Icon name="arrow-right" size={12} />
            </button>
          )}
          <div className="queue-list" role="listbox" aria-label="Work queue" tabIndex={0}
            aria-activedescendant={selected && shown.includes(selected) ? `row-${selected}` : undefined}
            onKeyDown={(e) => {
              if (e.key === "Enter" && e.target === e.currentTarget && selected) document.getElementById(`row-${selected}`)?.click();
            }}>
            {!drawn.length && (
              <EmptyState icon={query ? "search" : "check"} title={lane ? `Nothing in ${groupHeading[lane]}` : query ? "No matches" : view === "open" ? "Queue is clear" : `Nothing ${view}`}>
                {lane ? <Button variant="ghost" size="sm" onClick={() => setFocus(null)}>Show all work</Button> : query ? "Search covers titles, bodies, people and places." : view === "open" ? "New work from your connections lands here, ranked." : undefined}
              </EmptyState>
            )}
            {grouped.map((g) => {
              const rows = g.items.filter((i) => drawnTops.has(i.id));
              return rows.length > 0 && (
                <div key={g.kind ?? "all"}>
                  {g.kind && !lane && <div className={cx("urgency-group", `urgency-${g.kind}`)}>{groupHeading[g.kind]}<span>{g.items.length}</span></div>}
                  {rows.map((i) => row(i))}
                </div>
              );
            })}
            {more > 0 && (
              <div ref={moreRef} className="queue-more">
                <Button variant="ghost" size="sm" onClick={() => setLimit((l) => l + PAGE)}>Show {Math.min(more, PAGE)} more of {more}</Button>
              </div>
            )}
          </div>
        </section>
      </SidebarContent>
      <section className="pane work-pane">
        {selected === NEW ? (
          <NewChat project={project} onStarted={(itemId) => {
            // The composer glides from the middle of the page down to the
            // chat's foot instead of jumping there.
            const go = () => flushSync(() => {
              setView("open");
              setFocus(null);
              setSelected(itemId);
            });
            const doc = document as Document & { startViewTransition?: (f: () => void) => unknown };
            if (doc.startViewTransition && !matchMedia("(prefers-reduced-motion: reduce)").matches) doc.startViewTransition(go);
            else go();
          }} />
        ) : openStack ? (
          <StackPane stack={openStack} project={project} onAct={(a) => actOnStack(openStack, a)} onSelect={setSelected}
            onStarted={(itemId) => (setView("open"), setSelected(itemId))} />
        ) : isStackId(selected) ? (
          <EmptyState icon="check" title="Stack cleared">Pick something from the queue, or start a new chat.</EmptyState>
        ) : selected ? (
          <ItemPane key={selected} id={selected} arrived={arrived === selected} focusChat={clicked.id === selected ? clicked.n : undefined} onAct={act}
            back={previous?.to === selected ? { title: previous.title, go: () => {
              setTrail(trail.slice(0, -1));
              setSelected(previous.from);
            } } : undefined}
            onSelect={id => {
              if (selected === id) return;
              const title = titles.get(selected) ?? qc.getQueryData<QueueItem>(keys.item(selected))?.title ?? "previous item";
              setTrail([...trail.slice(-19), { from: selected, to: id, title }]);
              recheck.current = null;
              setSelected(id);
            }} />
        ) : (
          <EmptyState icon="inbox" title="Nothing selected">Pick something from the queue, or start a new chat.</EmptyState>
        )}
      </section>
    </div>
  );
}

/**
 * One queue row. Hover actions sit in an overlay on the right edge, on top
 * of the score and time, so showing them never moves or wraps any content.
 */
/** Byline parts worth showing: the source icon already says where it's
 *  from, so "tab" (and "you" on your own tasks) would only repeat it. */
function byline(item: QueueItem): string {
  const same = (v: string | null) => !!v && v.toLowerCase() === item.source.toLowerCase();
  const actor = item.source === "tab" && item.actor === "you" ? null : item.actor;
  return [actor, same(item.context) ? null : item.context].filter(Boolean).join(" · ");
}

export function QueueRow({ item, agent, workflow, status, waiting, hideProject, progress, onPin, parent, selected, leaving, onSelect, onAct, compact }: {
  item: QueueItem;
  /** The queue is filtered to one project, so naming it on each row repeats it. */
  hideProject?: boolean;
  /** Titles of the tasks this one waits on. */
  waiting?: string[];
  agent?: AgentActivity;
  /** Where the item's workflows stand, shown beside the agent's status. */
  workflow?: ItemWorkflowStatus;
  /** The task's one status; without it the row shows the agent's. */
  status?: TaskStatus | null;
  progress?: Progress;
  onPin?: () => void;
  parent?: string;
  selected: boolean;
  /** Animating out: "done" strikes it through first. */
  leaving?: Leaving;
  onSelect: () => void;
  onAct?: (a: "done" | "reopen" | { snooze: number }) => void;
  compact?: boolean;
}) {
  const { kind } = useApp();
  const k = kind(item.kind);
  const [menu, setMenu] = useState(false);
  const [ctx, setCtx] = useState<{ x: number; y: number } | null>(null);
  const [showScore, setShowScore] = useState(false);
  const by = byline(item);
  const snippet = !compact && item.body ? item.body : "";
  const sub = parent || by || snippet;
  const pinLabel = progress?.pinned ? "Unpin from queue" : "Pin in queue";
  const project = hideProject ? null : item.project_id ? <ProjectDot id={item.project_id} /> : item.suggestion ? <SuggestionChip item={item} /> : null;
  const pill = !agent && item.kind === "agent.needs_input" ? <SessionPill status="needs_input" />
    : !agent && item.kind === "agent.needs_review" ? <Badge tone="accent">Ready for review</Badge>
    : status ? <StatusPill status={agent ? { ...status, title: `${status.title} · chat updated ${timeAgo(agent.updated_at)}` } : status} />
    : agent ? <SessionPill status={agent.status} title={`Chat ${sessionLook[agent.status].label.toLowerCase()} · updated ${timeAgo(agent.updated_at)}`} /> : null;
  const waitingOn = !!waiting?.length && item.state !== "done" && (
    <span className="row-waiting" title={`Waiting on: ${waiting.join(", ")}`}>
      <Icon name="clock" size={11} /> Waiting{waiting.length > 1 ? ` on ${waiting.length}` : ""}
    </span>
  );
  const snoozed = item.state === "snoozed" && item.snoozed_until && <Badge icon="clock">{timeUntil(item.snoozed_until)}</Badge>;
  return (
    <div id={compact ? undefined : `row-${item.id}`} role="option" aria-selected={selected} className={cx("row", selected && "selected", (menu || ctx) && "menu-open", compact && "compact", leaving && "leaving", leaving === "done" && "leaving-done")} onClick={onSelect}
      onContextMenu={(e) => (e.preventDefault(), setMenu(false), setCtx({ x: e.clientX, y: e.clientY }))}>
      <span className="row-glyph">
        <SourceGlyph kind={item.kind} source={item.source} icon={k.icon} tone={k.tone} size={compact ? 24 : 28} />
        {leaving === "done" && <span className="row-check"><Icon name="check" size={compact ? 13 : 15} /></span>}
      </span>
      {/* Two lines of text, then the status line only when there's one. */}
      <div className="row-main">
        <div className="row-head">
          <FlapTitle as="div" className="row-title" id={item.id} text={item.title} />
          {progress?.pinned && <Icon name="pin" size={11} className="queue-pin" />}
          <span className="row-time" title={progress && "Latest activity"}>{timeAgo(progress?.at ?? item.occurred_at)}</span>
        </div>
        {(sub || project) && (
          <div className="row-sub">
            {project}
            {parent ? <span className="row-sub-text">↳ {parent}</span> : sub && <span className="row-sub-text">{by && <span className="row-byline">{by}</span>}{by && snippet && " · "}{snippet}</span>}
          </div>
        )}
        {(pill || workflow || waitingOn || snoozed) && (
          <div className="row-status">
            {pill}
            {workflow && <WorkflowPill status={workflow} />}
            {waitingOn}
            {snoozed}
          </div>
        )}
      </div>
      {onAct && (
        <div className="row-actions" onClick={(e) => e.stopPropagation()}>
          {item.state === "done" ? (
            <button className="row-action" title="Reopen" onClick={() => onAct("reopen")}>
              <Icon name="undo" size={15} />
            </button>
          ) : (
            <>
              {onPin && <button className={cx("row-action", progress?.pinned && "active")} title={pinLabel} aria-label={pinLabel} onClick={onPin}>
                <Icon name="pin" size={14} />
              </button>}
              <button className={cx("row-action", menu && "active")} title="Snooze" onClick={() => setMenu((v) => !v)}>
                <Icon name="clock" size={15} />
              </button>
              <button className="row-action" title="Done" onClick={() => onAct("done")}>
                <Icon name="check" size={15} />
              </button>
            </>
          )}
          {menu && <SnoozeMenu onPick={(m) => (setMenu(false), onAct({ snooze: m }))} onClose={() => setMenu(false)} />}
        </div>
      )}
      {ctx && (
        <RowContextMenu
          at={ctx}
          done={item.state === "done"}
          canAct={!!onAct}
          onClose={() => setCtx(null)}
          onAct={(a) => (setCtx(null), onAct?.(a))}
          pin={onPin && { label: pinLabel, act: onPin }}
          onScore={() => (setCtx(null), setShowScore(true))}
        />
      )}
      {showScore && <ScoreBreakdown item={item} onClose={() => setShowScore(false)} />}
    </div>
  );
}

/**
 * A stack's row: the shared entity, how many, and the newest one. Its
 * actions apply to every member.
 */
function StackRow({ stack: st, selected, onSelect, onAct }: {
  stack: Stack;
  selected: boolean;
  onSelect: () => void;
  onAct: (a: ItemAction) => void;
}) {
  const { kind } = useApp();
  const k = kind(st.kind);
  const [menu, setMenu] = useState(false);
  return (
    <div id={`row-${st.id}`} role="option" aria-selected={selected} className={cx("row", "stack-row", selected && "selected", menu && "menu-open")} onClick={onSelect}>
      <span className="row-glyph stack-glyph">
        <SourceGlyph kind={st.kind} source={st.newest.source} icon={k.icon} tone={k.tone} size={28} />
      </span>
      <div className="row-main">
        <div className="row-head">
          <div className="row-title">{st.label} <span className="stack-count">{st.items.length} {plural(k.label, st.items.length)}</span></div>
          <span className="row-time">{timeAgo(st.newest.occurred_at)}</span>
        </div>
        <div className="row-sub"><span className="row-sub-text">{st.newest.title}</span></div>
      </div>
      <div className="row-actions" onClick={(e) => e.stopPropagation()}>
        <button className={cx("row-action", menu && "active")} title="Snooze all" onClick={() => setMenu((v) => !v)}>
          <Icon name="clock" size={15} />
        </button>
        <button className="row-action" title="All done" onClick={() => onAct("done")}>
          <Icon name="check" size={15} />
        </button>
        {menu && <SnoozeMenu onPick={(m) => (setMenu(false), onAct({ snooze: m }))} onClose={() => setMenu(false)} />}
      </div>
    </div>
  );
}

/** A dropdown in the queue's toolbar: a quiet button naming the choice, and a menu of the rest. */
function BarMenu<T extends string | null>({ label, title, value, onChange, options, align, compact }: {
  compact?: boolean;
  label: React.ReactNode;
  title: string;
  value: T;
  onChange: (v: T) => void;
  options: { value: T; label: string; icon?: React.ReactNode; count?: number }[];
  align?: "right";
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => (window.removeEventListener("mousedown", onDown), window.removeEventListener("keydown", onKey));
  }, [open]);
  return (
    <span className="menu-anchor bar-menu" ref={ref}>
      <button className={cx("bar-trigger", open && "active", compact && "compact")} aria-label={compact ? title : undefined} title={title} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        {label}
        {!compact && <Icon name="chevron-down" size={11} />}
      </button>
      {open && (
        <div className={cx("menu", align === "right" && "right")} role="menu">
          {options.map((o) => (
            <button key={o.value ?? ""} role="menuitemradio" aria-checked={o.value === value} className={cx(o.value === value && "active")} onClick={() => (onChange(o.value), setOpen(false))}>
              <span className="bar-option">{o.icon}{o.label}{o.count !== undefined && <span className="count">{o.count}</span>}</span>
              {o.value === value && <Icon name="check" size={13} />}
            </button>
          ))}
        </div>
      )}
    </span>
  );
}

/** Right-click menu for a queue row: snooze, done, and why it ranks where it does. */
function RowContextMenu({ at, done, canAct, onClose, onAct, onScore, pin }: {
  at: { x: number; y: number };
  done: boolean;
  canAct: boolean;
  onClose: () => void;
  onAct: (a: "done" | "reopen" | { snooze: number }) => void;
  pin?: { label: string; act: () => void };
  onScore: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    const onDown = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && onClose();
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", onDown);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("blur", onClose);
    };
  }, [onClose]);
  // Keep the menu on screen near the window's right and bottom edges.
  const left = Math.min(at.x, window.innerWidth - 200);
  const top = Math.min(at.y, window.innerHeight - 260);
  return (
    <div className="menu context-menu" ref={ref} role="menu" style={{ left, top }} onClick={(e) => e.stopPropagation()}>
      {pin && <button role="menuitem" onClick={() => { onClose(); pin.act(); }}>{pin.label}</button>}
      {canAct && !done && (
        <>
          <div className="menu-label">Snooze</div>
          {snoozeOptions.map((o) => (
            <button key={o.key} role="menuitem" onClick={() => onAct({ snooze: o.minutes() })}>{o.label}</button>
          ))}
          <div className="menu-sep" />
          <button role="menuitem" onClick={() => onAct("done")}>Mark done</button>
        </>
      )}
      {canAct && done && <button role="menuitem" onClick={() => onAct("reopen")}>Reopen</button>}
      {canAct && <div className="menu-sep" />}
      <button role="menuitem" onClick={onScore}>View score</button>
    </div>
  );
}

/**
 * A closed row's exit. Done strikes the title through and pops a check on
 * the glyph (CSS, from the leaving-done class), then the row slides right and
 * folds away so the rows below glide up. Snooze and Reopen skip the strike.
 */
async function animateOut(id: string, done: boolean) {
  const el = document.getElementById(`row-${id}`);
  if (!el || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const h = el.offsetHeight;
  try {
    await el.animate([{ transform: "none", opacity: 1 }, { transform: "translateX(56px)", opacity: 0 }], { duration: 220, delay: done ? 360 : 0, easing: "cubic-bezier(.5, 0, .9, .4)", fill: "forwards" }).finished;
    await el.animate([{ height: `${h}px` }, { height: "0px", paddingTop: "0px", paddingBottom: "0px" }], { duration: 180, easing: "cubic-bezier(.4, 0, .2, 1)", fill: "forwards" }).finished;
  } catch {
    /* cancelled: Done was called off and the row is back */
  }
}
