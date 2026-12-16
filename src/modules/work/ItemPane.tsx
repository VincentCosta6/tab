import { editing, modalOpen } from "../../design/keyboard";
import { lazy, Suspense, useEffect, useMemo, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Badge, Button, UrgencyLabel, cx } from "../../design/components";
import { FlapTitle } from "../../design/FlapTitle";
import { OpenMenu } from "../../design/OpenMenu";
import { StageHost } from "../../design/FileStage";
import { SourceGlyph } from "../../design/brands";
import { api } from "../../lib/api";
import { useApp } from "../../lib/app-context";
import { timeAgo, timeUntil } from "../../lib/format";
import { useChat, useItem, useWorkflowActivity } from "../../lib/hooks";
import { isPinned, useThreadFiles } from "../../lib/threadFiles";
import { offerDone } from "../../lib/nav";
import { keys } from "../../lib/query";
import type { EntityRef, QueueItem } from "../../lib/types";
import { CloudGaps } from "../connections/CloudGaps";
import { parsePullUrl } from "../github/pulls";
import { ChatView, DevicePill, SandboxPill, StrictPill } from "./Chat";
import { ContextDrawer } from "./ContextDrawer";
import { ContextRail } from "./ContextRail";
import { actOnItem, type ItemAction } from "./optimistic";
import { ReadModeSwitch, Reader, useHasRich, useReadMode } from "./Reader";
import { ProjectPicker, useProjectTint } from "./Projects";
import { RouteOffer } from "./Routing";
import { SnoozeMenu } from "./SnoozeMenu";
import { Timeline } from "./Timeline";
import { WorkflowIdeaCard } from "./WorkflowIdea";
import { ItemWorkflows, WorkflowPill } from "./WorkflowStatus";

const ReviewView = lazy(() => import("../github/review/Workspace"));

/** An item: header and actions, its rolled-up context, and a chat with an agent about it. */
export function ItemPane({ id, arrived, focusChat, onAct, onSelect }: {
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
  const [snoozeOpen, setSnoozeOpen] = useState(false);
  const [showRuns, setShowRuns] = useState(false);
  const [reviewing, setReviewing] = useState(false);
  // After filing it by hand: offer to send the rest of its container there too.
  const [offer, setOffer] = useState<{ itemId: string; projectId: string; container: EntityRef } | null>(null);
  const { data: chat } = useChat(id);
  const workflow = useWorkflowActivity().get(id);
  const all = useThreadFiles(chat);
  const files = useMemo(() => all.filter(isPinned), [all]);
  const [readMode, setReadMode] = useReadMode();
  const tint = useProjectTint(item?.project_id);
  const chatCount = chat?.messages.filter((m) => m.role === "user" || (m.role === "assistant" && m.kind === "text")).length ?? 0;
  // Mail is for reading: open on the message. Everything else opens on the chat.
  const [tab, setTab] = useState<"content" | "chat" | "timeline">(() => (id && item?.kind.startsWith("email.") ? "content" : "chat"));
  useEffect(() => {
    if (item?.kind.startsWith("email.") && !chatCount) setTab("content");
    // Only when the item first loads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [item?.id]);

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
      if (e.key === "e") item.state === "done" ? reopen(item) : done(item);
      if (e.key === "s") setSnoozeOpen(true);
      if (e.key === "r" && pull) setReviewing(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  if (!item) return <div className="pane-loading"><div className="skeleton" /></div>;

  if (reviewing && pull)
    return (
      <div className="rv-takeover">
        <Suspense fallback={<div className="pane-loading"><div className="skeleton" /></div>}>
          <ReviewView
            repo={pull.repo}
            number={pull.number}
            sample={item.source === "demo"}
            onBack={() => setReviewing(false)}
            onMerged={() => item.state !== "done" && offerDone({ itemId: item.id, message: "Pull request merged", icon: "git-merge", tone: "merged", back: { tab: "work", itemId: item.id } })}
          />
        </Suspense>
      </div>
    );

  const k = kind(item.kind);
  const r = item.ranking;
  return (
    <div className={cx("item-pane", tint.className, arrived && "arrived")} style={tint.style}>
      <header className="item-head" data-tauri-drag-region>
        <div className="item-head-glyph">
          <SourceGlyph kind={item.kind} source={item.source} icon={k.icon} tone={k.tone} size={34} />
        </div>
        <ItemTitle item={item} />
        <div className="item-meta" data-tauri-drag-region>
              <span className="item-project" title={item.routed_by ? `tab filed it here: ${item.routed_by}` : undefined}>
                <ProjectPicker value={item.project_id ?? null} onChange={(p) => move(item, p)} compact />
              </span>
              <Badge tone={k.tone}>{k.label}</Badge>
              {r && <UrgencyLabel urgency={r.urgency} />}
              {item.actor && <span className="item-who" title={item.actor}>{item.actor}</span>}
              {item.context && <span className="item-where" title={item.context}>· {item.context}</span>}
              <span className="item-when">· {timeAgo(item.occurred_at)}</span>
              {item.state === "snoozed" && item.snoozed_until && <Badge icon="clock">back in {timeUntil(item.snoozed_until)}</Badge>}
              {item.state === "done" && <Badge tone="success" icon="check">Done</Badge>}
              {workflow && (
                <button className="item-wf-pill" title="See the item's workflow runs" aria-expanded={showRuns} onClick={() => setShowRuns(!showRuns)}>
                  <WorkflowPill status={workflow} />
                </button>
              )}
            </div>
        <div className="item-actions">
          {pull && <Button size="sm" icon="code" shortcut="R" title="Review (R)" onClick={() => setReviewing(true)}>Review</Button>}
          {item.url && <OpenMenu url={item.url} onOpenInTab={pull ? () => setReviewing(true) : undefined} tabLabel="Open in tab (review)" />}
          {item.state !== "done" && (
            <span className="menu-anchor">
              <Button size="sm" icon="clock" shortcut="S" title="Snooze (S)" aria-haspopup="menu" aria-expanded={snoozeOpen} onClick={() => setSnoozeOpen((v) => !v)}>Snooze</Button>
              {snoozeOpen && <SnoozeMenu style={{ right: 0 }} onPick={(m) => snooze(item, m)} onClose={() => setSnoozeOpen(false)} />}
            </span>
          )}
          {item.state === "done" ? (
            <Button size="sm" icon="undo" shortcut="E" title="Reopen (E)" onClick={() => reopen(item)}>Reopen</Button>
          ) : (
            <Button size="sm" variant="primary" icon="check" shortcut="E" title="Done (E)" className="item-done" onClick={() => done(item)}>Done</Button>
          )}
        </div>
      </header>
      {offer?.itemId === item.id && item.project_id === offer.projectId && (
        <RouteOffer projectId={offer.projectId} container={offer.container} onDone={() => setOffer(null)} />
      )}
      <ContextDrawer
        item={item}
        onSelect={onSelect}
        left={
          <>
            <div className="pane-tabs" role="tablist">
              {(["content", "chat", "timeline"] as const).map((t) => (
                <button key={t} role="tab" aria-selected={tab === t} className={cx("pane-tab", tab === t && "active")} onClick={() => setTab(t)}>
                  {t === "chat" ? "Chat" : t === "timeline" ? "Timeline" : item.kind.startsWith("email.") ? "Email" : "Details"}
                  {t === "chat" && chatCount > 0 && <span className="pane-tab-count">{chatCount}</span>}
                </button>
              ))}
            </div>
            <div className="pane-pills">
              {chat?.session && <DevicePill session={chat.session} />}
              <SandboxPill />
              <StrictPill kind={chat?.session?.agent} />
            </div>
          </>
        }
        right={tab === "content" && <RichSwitch item={item} mode={readMode} onChange={setReadMode} />}
      />
      <div className="item-activity">
        <ItemWorkflows itemId={item.id} expanded={showRuns} onToggle={() => setShowRuns(!showRuns)} />
        <CloudGaps itemId={item.id} />
        <WorkflowIdeaCard item={item} />
      </div>
      {/* A file opened from the chat takes the middle; the chat docks on its right. */}
      <StageHost className="item-body" title={item.title} files={files}>
        <ChatView item={item} body={tab === "timeline" ? <Timeline itemId={item.id} /> : <Reader item={item} mode={readMode} />} showBody={tab !== "chat"} onSent={() => setTab("chat")} focus={focusChat} />
        <ContextRail key={item.id} item={item} onSelect={onSelect} />
      </StageHost>
    </div>
  );
}

function RichSwitch({ item, mode, onChange }: { item: QueueItem; mode: "rich" | "plain"; onChange: (m: "rich" | "plain") => void }) {
  return useHasRich(item) ? <ReadModeSwitch mode={mode} onChange={onChange} /> : null;
}

/**
 * The item's title. Chats started in tab can be renamed by clicking it; a
 * name you give it is yours, and the titler leaves it alone from then on.
 */
function ItemTitle({ item }: { item: QueueItem }) {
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
  return (
    <FlapTitle
      as="h2"
      className={cx("item-title", renamable && "item-title-renamable")}
      id={item.id}
      text={item.title}
      still={item.title === mine}
      title={renamable ? `${item.title}\nClick to rename` : item.title}
      onClick={renamable ? () => setEditing(item.title) : undefined}
    />
  );
}
