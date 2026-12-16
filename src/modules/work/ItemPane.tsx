import { editing, modalOpen } from "../../design/keyboard";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Badge, Button, UrgencyLabel, cx } from "../../design/components";
import { FlapTitle } from "../../design/FlapTitle";
import { OpenMenu } from "../../design/OpenMenu";
import { StageHost } from "../../design/FileStage";
import { SourceGlyph } from "../../design/brands";
import { api } from "../../lib/api";
import { useApp } from "../../lib/app-context";
import { timeAgo, timeUntil } from "../../lib/format";
import { useChat, useConfig, useItem, useWorkflowActivity } from "../../lib/hooks";
import { isPinned, pairTools, useThreadFiles } from "../../lib/threadFiles";
import { offerDone } from "../../lib/nav";
import { keys } from "../../lib/query";
import type { EntityRef, QueueItem } from "../../lib/types";
import { CloudGaps } from "../connections/CloudGaps";
import { parsePullUrl } from "../github/pulls";
import { ChatView, ItemSession, type ChatMode } from "./Chat";
import { ContextDrawer } from "./ContextDrawer";
import { ContextRail } from "./ContextRail";
import { chatPulls, type ChatJump } from "./chatResults";
import { Icon } from "../../design/icons";
import { actOnItem, type ItemAction } from "./optimistic";
import { Reader } from "./Reader";
import { ProjectPicker, useProjectTint } from "./Projects";
import { RouteOffer } from "./Routing";
import { SnoozeMenu } from "./SnoozeMenu";
import { Timeline } from "./Timeline";
import { WorkflowIdeaCard } from "./WorkflowIdea";
import { ItemWorkflows, WorkflowPill } from "./WorkflowStatus";

import { ChatReview, PullChanges } from "./PullChanges";
import type { PullRef } from "../github/pullRefs";
import "./item-header.css";

type ItemView = ChatMode | "content" | "timeline";

/** An item: header and actions, its rolled-up context, and a chat with an agent about it. */
export function ItemPane({ id, arrived, focusChat, onAct, onSelect, back }: {
  back?: { title: string; go: () => void };
  id: string;
  /** Opened because the item before it was closed: it rises in. */
  arrived?: boolean;
  /** Set (and bumped) when the item is clicked open: the chat box takes focus. */
  focusChat?: number;
  /** Done and Snooze go through Work, which animates the row out and opens the next item. */
  onAct: (item: QueueItem, action: ItemAction) => void;
  onSelect: (id: string) => void;
}) {
  const { kind } = useApp();
  const qc = useQueryClient();
  const { data: item } = useItem(id);
  const [info, setInfo] = useState(false);
  const infoId = useId();
  const { data: config } = useConfig();
  const [snoozeOpen, setSnoozeOpen] = useState(false);
  const [showRuns, setShowRuns] = useState(false);
  const pane = useRef<HTMLDivElement>(null);
  const [wide, setWide] = useState(false);
  const [overlay, setOverlay] = useState(false);
  const [docked, setDocked] = useState(() => {
    try { return localStorage.getItem("tab.contextDock") !== "hidden"; } catch { return true; }
  });
  const [jump, setJump] = useState<ChatJump>();
  const railOpen = wide ? docked : overlay;
  const showContext = (open: boolean) => {
    if (!wide) return setOverlay(open);
    setDocked(open);
    try { localStorage.setItem("tab.contextDock", open ? "visible" : "hidden"); } catch { /* session only */ }
  };
  const [reviewing, setReviewing] = useState<(PullRef & { local?: boolean }) | null>(null);
  useEffect(() => { setReviewing(null); }, [id]);
  useEffect(() => {
    const el = pane.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) => {
      setWide(entry.contentRect.width >= 830);
      if (entry.contentRect.width >= 830) setOverlay(false);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [item?.id]);
  // After filing it by hand: offer to send the rest of its container there too.
  const [offer, setOffer] = useState<{ itemId: string; projectId: string; container: EntityRef } | null>(null);
  const { data: chat } = useChat(id);
  const pulls = useMemo(() => {
    const messages = chat?.messages ?? [];
    return chatPulls(messages, pairTools(messages));
  }, [chat?.messages]);
  const workflow = useWorkflowActivity().get(id);
  const all = useThreadFiles(chat);
  const files = useMemo(() => all.filter(isPinned), [all]);
  const tint = useProjectTint(item?.project_id);
  const email = item?.kind.startsWith("email.");
  const [chosen, setChosen] = useState<ItemView>();
  const [lastChat, setLastChat] = useState<ChatMode>();
  const chatMode = lastChat ?? config?.agent.chat_view ?? "results";
  const tab = chosen ?? (email ? "content" : chatMode);
  const showChat = tab === "results" || tab === "transcript";
  const setTab = (view: ItemView) => {
    setChosen(view);
    if (view === "results" || view === "transcript") setLastChat(view);
  };
  const jumpToChat = (target: ChatJump) => {
    setJump(target);
    setTab(chatMode);
    setOverlay(false);
  };

  const pull = item ? parsePullUrl(item.url) : null;

  // Optimistic (see actOnItem): the pane and queue change before the engine
  // answers. Done and Snooze go through Work so the row animates out and the
  // next item opens; Reopen keeps this item open.
  const done = (i: QueueItem) => onAct(i, "done");
  const snooze = (i: QueueItem, minutes: number) => (setSnoozeOpen(false), onAct(i, { snooze: minutes }));
  const move = async (i: QueueItem, projectId: string | null) => {
    const next = await api.itemSetProject(i.id, projectId);
    if (next) qc.setQueryData(keys.item(i.id), next);
    qc.invalidateQueries({ queryKey: keys.allItems });
    setOffer(null);
    if (projectId) {
      const container = await api.routeOffer(i.id).catch(() => null);
      if (container) setOffer({ itemId: i.id, projectId, container });
    }
  };
  const reopen = (i: QueueItem) => void actOnItem(qc, i, "reopen").catch((e) => console.warn("item action failed", e));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!item || editing(e.target) || e.metaKey || e.ctrlKey || e.altKey || e.isComposing || reviewing) return;
      if (snoozeOpen || e.defaultPrevented ||
          modalOpen() || document.querySelector('[role="menu"]')) return;
      if (e.key === "c") {
        e.preventDefault();
        showContext(true);
        requestAnimationFrame(() => pane.current?.querySelector<HTMLInputElement>(".ctx-find input")?.focus());
      }
      if (e.key === "Escape") {
        if (overlay) setOverlay(false);
        else if (info) setInfo(false);
      }
      if (e.key === "e") item.state === "done" ? reopen(item) : done(item);
      if (e.key === "s" && item.state !== "done") setSnoozeOpen(true);
      if (e.key === "r" && pull) setReviewing({ ...pull, local: true });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  if (!item) return <div className="pane-loading"><div className="skeleton" /></div>;

  const samePull = !!pull && pull.url.toLowerCase() === reviewing?.url.toLowerCase();
  const k = kind(item.kind);
  const r = item.ranking;
  const toggleInfo = () => setInfo(v => !v);
  const views: Record<ItemView, string> = {
    results: "Results", transcript: "Transcript", content: email ? "Email" : "Details", timeline: "Timeline",
  };
  return (
    <>
    <ChatReview.Provider value={setReviewing}>
    <div onClickCapture={e => {
      if (e.metaKey || e.ctrlKey || e.shiftKey || !(e.target instanceof Element)) return;
      const target = parsePullUrl(e.target.closest("a")?.getAttribute("href"));
      if (!target) return;
      e.preventDefault();
      e.stopPropagation();
      setReviewing(target);
    }} ref={pane} className={cx("item-pane", tint.className, arrived && "arrived")} style={tint.style}>
      <header className="item-heading" data-tauri-drag-region>
        <div className="item-line" data-tauri-drag-region>
          {back && <button className="icon-btn" title={`Back to ${back.title}`} aria-label={`Back to ${back.title}`} onClick={back.go}>
            <Icon name="arrow-left" size={15} />
          </button>}
          <div className="item-identity" data-tauri-drag-region>
            <SourceGlyph kind={item.kind} source={item.source} icon={k.icon} tone={k.tone} size={24} />
            <ItemTitle item={item} pull={pull} kindLabel={k.label} onExpand={toggleInfo} />
            <button className="item-info-toggle" aria-expanded={info} aria-controls={infoId} aria-label="Item information"
              title="Item information and project" onClick={toggleInfo}>
              <Icon name="chevron-down" size={13} />
            </button>
          </div>
          <div className="item-commands">
            {pull && <Button size="sm" className="review-item" icon="code" title="Review (R)" onClick={() => setReviewing({ ...pull, local: true })}>Review</Button>}
            {item.url && <OpenMenu url={item.url} onOpenInTab={pull ? () => setReviewing({ ...pull, local: true }) : undefined} tabLabel="Open in tab (review)" />}
            {item.state !== "done" && <span className="menu-anchor">
              <button className="icon-btn" title="Snooze (S)" aria-label="Snooze" aria-haspopup="menu" aria-expanded={snoozeOpen} onClick={() => setSnoozeOpen(v => !v)}>
                <Icon name="clock" size={15} />
              </button>
              {snoozeOpen && <SnoozeMenu style={{ right: 0 }} onPick={(m) => snooze(item, m)} onClose={() => setSnoozeOpen(false)} />}
            </span>}
            {item.state === "done" ? (
              <Button size="sm" icon="undo" title="Reopen (E)" className="item-complete" onClick={() => reopen(item)}>Reopen</Button>
            ) : (
              <Button size="sm" icon="check" title="Done (E)" className="item-complete" onClick={() => done(item)}>Done</Button>
            )}
          </div>
        </div>
        <div className="item-info" id={infoId} hidden={!info}>
          <div className="item-facts">
            <span title={item.routed_by ? `Filed here by Tab · ${item.routed_by}` : undefined}>
              <ProjectPicker value={item.project_id ?? null} onChange={p => move(item, p)} compact />
            </span>
            <span>{k.label}</span>
            {r && <UrgencyLabel urgency={r.urgency} />}
            {item.actor && <span>{item.actor}</span>}
            {item.context && item.context !== item.source && <span>{item.context}</span>}
            <time dateTime={item.occurred_at} title={new Date(item.occurred_at).toLocaleString()}>{timeAgo(item.occurred_at)}</time>
            {workflow && <button className="item-wf-pill" title="Workflow runs" aria-expanded={showRuns} onClick={() => setShowRuns(!showRuns)}>
              <WorkflowPill status={workflow} />
            </button>}
          </div>
          {info && <div className="item-facts"><ItemSession chat={chat} /></div>}
        </div>
      </header>
      {offer?.itemId === item.id && item.project_id === offer.projectId && (
        <RouteOffer projectId={offer.projectId} container={offer.container} onDone={() => setOffer(null)} />
      )}
      <ContextDrawer item={item} onSelect={onSelect} rail={{ open: railOpen, toggle: () => showContext(!railOpen) }}
        left={<div className="item-tabs" role="tablist" aria-label="Item view">
          {(Object.keys(views) as ItemView[]).map(t => (
            <button key={t} role="tab" aria-selected={tab === t} tabIndex={tab === t ? 0 : -1} onClick={() => setTab(t)}>
              {views[t]}
            </button>
          ))}
        </div>}
        right={<>
          {item.state === "snoozed" && item.snoozed_until && <Badge icon="clock" title={new Date(item.snoozed_until).toLocaleString()}>
            <span className="return-label">Back in </span>{timeUntil(item.snoozed_until)}
          </Badge>}
          {!info && <ItemSession chat={chat} onExpand={() => setInfo(true)} />}
        </>}
      />
      <div className="item-activity">
        <ItemWorkflows itemId={item.id} expanded={showRuns} onToggle={() => setShowRuns(!showRuns)} />
        <CloudGaps itemId={item.id} />
        <WorkflowIdeaCard item={item} />
      </div>
      {/* A file opened from the chat takes the middle; the chat docks on its right. */}
      <StageHost className="item-body" title={item.title} files={files}>
        <ChatView item={item} pulls={pulls} mode={chatMode} jump={jump}
          body={tab === "timeline" ? <Timeline itemId={item.id} events={pulls.events} onJump={jumpToChat} /> : <Reader item={item} />}
          showBody={!showChat} onSent={() => setTab(chatMode)} focus={focusChat} />
        {railOpen && <>
          {!wide && <button className="ctx-scrim" aria-label="Dismiss context" onClick={() => setOverlay(false)} />}
          <ContextRail key={item.id} item={item} chat={chat} onSelect={onSelect} overlay={!wide}
            onClose={() => showContext(false)}
            onJump={jumpToChat} />
        </>}
      </StageHost>
    </div>
    </ChatReview.Provider>
    {reviewing && <PullChanges pull={reviewing} sample={samePull && item.source === "demo"} local={reviewing.local}
      onBack={() => setReviewing(null)}
      onMerged={samePull ? () => item.state !== "done" && offerDone({ itemId: item.id, message: "Pull request merged", icon: "git-merge", tone: "merged", back: { tab: "work", itemId: item.id } }) : undefined} />}
    </>
  );
}

/**
 * The item's title. Chats started in tab can be renamed by clicking it; a
 * name you give it is yours, and the titler leaves it alone from then on.
 */
function ItemTitle({ item, pull, kindLabel, onExpand }: {
  item: QueueItem;
  pull: PullRef | null;
  kindLabel: string;
  onExpand: () => void;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const [mine, setMine] = useState<string | null>(null);
  const renamable = item.source === "tab";
  const save = async () => {
    const next = editing?.trim();
    setEditing(null);
    if (!next || next === item.title) return;
    setMine(next);
    // The queue and this pane update from the item_changed event.
    await api.renameItem(item.id, next).catch(() => setMine(null));
  };
  if (editing !== null)
    return (
      <input
        className="item-title item-title-edit"
        autoFocus
        value={editing}
        maxLength={200}
        aria-label="Title"
        onChange={(e) => setEditing(e.target.value)}
        onFocus={(e) => e.target.select()}
        onBlur={save}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") setEditing(null);
        }}
      />
    );
  // Keep the number readable even when a long PR title is truncated.
  if (!renamable) {
    const suffix = pull && ` (#${pull.number})`;
    const title = suffix && item.title.endsWith(suffix) ? item.title.slice(0, -suffix.length) : item.title;
    // The kind is already in the queue and in Item information.
    const prefix = `${kindLabel}: `;
    const text = pull && title.startsWith(prefix) ? title.slice(prefix.length) || title : title;
    return (
      <h2 className="item-title item-title-source" aria-label={item.title} title={item.title} onClick={onExpand}>
        <FlapTitle id={item.id} text={text} />
        {pull && <small>#{pull.number}</small>}
      </h2>
    );
  }
  return (
    <FlapTitle
      as="h2"
      className="item-title item-title-renamable"
      id={item.id}
      text={item.title}
      still={item.title === mine}
      title={`${item.title}\nClick to rename`}
      tabIndex={0}
      onKeyDown={e => { if (e.key === "Enter") setEditing(item.title); }}
      onClick={() => setEditing(item.title)}
    />
  );
}
