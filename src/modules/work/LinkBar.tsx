import { useContext, useEffect, useState } from "react";
import { useItemContext } from "../../lib/hooks";
import { linkPreviewOptions } from "../../lib/linkPreview";
import { checkStatus } from "../github/preview";
import { isMergedPull, parsePullUrl, uniquePulls, type PullRef } from "../github/pullRefs";
import { ChatReview, PullChanges } from "./PullChanges";
import "./pulls.css";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { cx } from "../../design/components";
import { Icon } from "../../design/icons";
import { api } from "../../lib/api";
import { timeAgo } from "../../lib/format";
import { openLink, parseLink, type LinkPreview } from "../../lib/links";
import { keys } from "../../lib/query";
import type { AutofixWatch, ContextStatus, QueueItem } from "../../lib/types";
import { useContextStatus } from "./taskStatus";

export function SessionPulls({ urls }: { urls: string[] }) {
  return <PullList pulls={uniquePulls(urls)} />;
}

export function LinkBar({ item, urls }: { item: QueueItem; urls: string[] }) {
  const itemId = item.id;
  const { data: context } = useItemContext(itemId);
  const statuses = useContextStatus([itemId]).get(itemId) ?? [];
  const qc = useQueryClient();
  const { data: watches = [] } = useQuery({
    queryKey: keys.autofix(itemId),
    queryFn: () => api.autofixList(itemId),
    refetchInterval: 30_000,
  });
  const pulls = uniquePulls([
    ...urls, item.url,
    ...(context?.entries ?? []).filter(e => e.section === "context").map(e => e.url ?? e.ref_item?.url),
    ...statuses.map(s => s.url),
    ...watches.filter(w => w.enabled).map(w => w.url),
  ]);
  const shown = statuses.filter((s) => s.url && !parsePullUrl(s.url) && s.reference && !watches.some((w) => w.url === s.url && w.dismissed));
  if (!shown.length && !pulls.length) return null;

  const update = (p: Promise<AutofixWatch[]>) =>
    p.then((w) => qc.setQueryData(keys.autofix(itemId), w)).catch(() => qc.invalidateQueries({ queryKey: keys.autofix(itemId) }));

  return (
    <>
    <PullList pulls={pulls} itemId={itemId} statuses={statuses} watches={watches} />
    {shown.length > 0 && <div className="link-bars">
      {shown.map((s) => (
        <Bar
          key={s.url}
          status={s}
          watch={watches.find((w) => w.url === s.url)}
          onAutofix={(on) => {
            // Shown right away: turning it on also checks the PR first.
            qc.setQueryData<AutofixWatch[]>(keys.autofix(itemId), (ws = []) =>
              ws.some((w) => w.url === s.url) ? ws.map((w) => (w.url === s.url ? { ...w, enabled: on } : w)) : ws.concat({ item_id: itemId, url: s.url!, enabled: on, dismissed: false, active_at: new Date().toISOString(), next_at: null, checked_at: null, head: null, handled: [], last: null }));
            update(api.autofixSet(itemId, s.url!, on));
          }}
          onDismiss={() => update(api.autofixDismiss(itemId, s.url!, true))}
        />
      ))}
    </div>}
    </>
  );
}

function Bar({ status: s, watch, onAutofix, onDismiss }: { status: ContextStatus; watch?: AutofixWatch; onAutofix: (on: boolean) => void; onDismiss: () => void }) {
  const on = !!watch?.enabled;
  const autofixTitle = on
    ? `Autofix is on: checks every minute, less often when nothing changes.${watch?.last ? ` ${watch.last}` : ""}${watch?.checked_at ? ` (${timeAgo(watch.checked_at)})` : ""}.`
    : "Autofix: watch for failing checks and review comments and have the agent fix or answer them";
  return (
    <div className="link-bar">
      <button className="link-bar-main" title={s.detail ?? undefined} onClick={(e) => openLink(s.url!, e)}>
        <span className={cx("link-bar-icon", `tone-${s.tone}`)}><Icon name={s.icon ?? "link"} size={14} /></span>
        <span className="link-bar-ref">{s.reference}</span>
        <span className="link-bar-title">{s.title ?? s.detail}</span>
        <span className={cx("link-bar-state", `tone-${s.tone}`)}>{s.label}</span>
      </button>
      {s.autofix && (
        <label className="link-bar-autofix" title={autofixTitle}>
          <input type="checkbox" checked={on} onChange={(e) => onAutofix(e.target.checked)} />
          Autofix PR
        </label>
      )}
      <button className="link-bar-btn" title="Hide this bar (turns autofix off)" aria-label="Dismiss" onClick={onDismiss}>
        <Icon name="x" size={14} />
      </button>
    </div>
  );
}

function pullKey(url: string | null) {
  return parsePullUrl(url)?.url.toLowerCase();
}

function PullList({ pulls, itemId, statuses = [], watches = [] }: {
  pulls: PullRef[]; itemId?: string; statuses?: ContextStatus[]; watches?: AutofixWatch[];
}) {
  const [folded, setFolded] = useState(false);
  const [showHidden, setShowHidden] = useState(false);
  const [showMerged, setShowMerged] = useState(false);
  const [limit, setLimit] = useState(8);
  const [selected, setSelected] = useState<PullRef | null>(null);
  const review = useContext(ChatReview) ?? setSelected;
  const byStatus = new Map(statuses.map(s => [pullKey(s.url), s]));
  const byWatch = new Map(watches.map(w => [pullKey(w.url), w]));
  // Limit background requests on long histories. An active watch is
  // always included, even if its PR was first mentioned many turns ago.
  const page = pulls.filter((p, i) => i < limit || byWatch.get(p.url.toLowerCase())?.enabled);
  const previews = useQueries({ queries: page.map(p =>
    linkPreviewOptions(parseLink(p.url), !byWatch.get(p.url.toLowerCase())?.dismissed)) });
  const rows = page.map((pull, index) => {
    const key = pull.url.toLowerCase();
    return { pull, status: byStatus.get(key), watch: byWatch.get(key), sum: previews[index].data, isError: previews[index].isError };
  });
  const visible = rows.filter(row => !row.watch?.dismissed);
  const hidden = rows.length - visible.length;
  const merged = itemId ? visible.filter(row => isMergedPull(row.sum, row.status)) : [];
  const current = itemId ? visible.filter(row => !isMergedPull(row.sum, row.status)) : visible;
  useEffect(() => { if (!hidden) setShowHidden(false); }, [hidden]);
  if (!pulls.length) return null;
  const watching = current.filter(row => row.watch?.enabled).length;
  const shown = [...current, ...(showMerged ? merged : []), ...(showHidden ? rows.filter(r => r.watch?.dismissed) : [])];
  return <section className="chat-pulls" aria-label="Pull requests">
    <div className="pull-list-head">
      <button className="pull-list-heading" aria-expanded={!folded} onClick={() => setFolded(!folded)}>
        <Icon name={folded ? "chevron-right" : "chevron-down"} size={13} />
        Pull requests <span>{shown.length}</span>
        {watching > 0 && <span className="pull-watching"><Icon name="zap" size={12} /> Watching {watching}</span>}
      </button>
      {merged.length > 0 && <button className="pull-more" aria-pressed={showMerged} onClick={() => {
        setShowMerged(!showMerged);
        setFolded(false);
      }}>{showMerged ? "Hide merged" : `Show merged (${merged.length})`}</button>}
      {hidden > 0 && <button className="pull-more" aria-pressed={showHidden} onClick={() => {
        setShowHidden(!showHidden);
        setFolded(false);
      }}>{showHidden ? "Hide dismissed" : `Show ${hidden} hidden`}</button>}
    </div>
    <div className="pull-rows" hidden={folded}>
      {shown.map(row => <PullRow key={row.pull.url.toLowerCase()} {...row} itemId={itemId} onReview={review} />)}
      {page.length < pulls.length && <button className="pull-more" onClick={() => setLimit(limit + 8)}>Load older PRs ({pulls.length - page.length})</button>}
    </div>
    {selected && <PullChanges pull={selected} onBack={() => setSelected(null)} />}
  </section>;
}

function PullRow({ pull, itemId, status, watch, onReview, sum, isError }: {
  sum?: LinkPreview; isError: boolean;
  pull: PullRef; itemId?: string; status?: ContextStatus; watch?: AutofixWatch; onReview: (p: PullRef) => void;
}) {
  const qc = useQueryClient();
  const [pending, setPending] = useState<"enable" | "disable" | "dismiss">();
  const [error, setError] = useState("");
  const on = pending === "enable" || (!!watch?.enabled && pending !== "disable");
  const hideLabel = watch?.dismissed ? "Restore" : "Hide";
  const name = `${pull.repo} #${pull.number}`;
  const title = sum?.title || status?.title || name;
  const s = sum?.pull;
  const finished = sum?.final || status?.finished;
  const primary = status?.tone === "merged" ? status : sum?.status ?? status;
  const ci = s?.checks && !finished ? checkStatus[s.checks] : null;
  const threads = s?.open_threads && !finished ? s.open_threads : 0;
  const canWatch = !finished && (status?.autofix || s?.state === "open" || s?.state === "draft");
  const hint = "Watch comments, CI and merge conflicts. The agent can push fixes and reply to reviewers. Stops on close or merge.";
  const update = async (action: "enable" | "disable" | "dismiss") => {
    if (!itemId || pending !== undefined) return;
    setPending(action);
    setError("");
    try {
      const url = watch?.url ?? status?.url ?? pull.url;
      const next = await (action === "dismiss" ? api.autofixDismiss(itemId, url, !watch?.dismissed)
        : api.autofixSet(itemId, url, action === "enable"));
      qc.setQueryData(keys.autofix(itemId), next);
    } catch (e) {
      setError(`Couldn't update this PR. ${String(e)}`);
    } finally {
      setPending(undefined);
      void qc.invalidateQueries({ queryKey: keys.autofix(itemId) });
    }
  };
  const signal = watch?.dismissed ? "Hidden" : primary?.label ?? (isError ? "Status unavailable" : "Checking…");
  const description = [name, title !== name && title, s?.state, signal, ci && ci.label !== signal && ci.label,
    threads && `${threads} unresolved`].filter(Boolean).join(" · ");
  return <div className={cx("pull-row", itemId && "can-hide")}>
    <button className="pull-open" title={`View changes · ${description}`} aria-label={`View changes for ${description}`}
      onClick={e => e.metaKey || e.ctrlKey || e.shiftKey ? void openLink(pull.url, e) : onReview(pull)}>
      <Icon name={s?.state === "merged" ? "git-merge" : s?.state === "closed" ? "git-pull-request-closed" : s?.state === "draft" ? "git-pull-request-draft" : "git-pull-request"}
        size={15} className={cx("pull-icon", "tone-" + (s?.state === "open" ? "success" : primary?.tone ?? "neutral"))} />
      <span className="pull-content">
        <span className="pull-title">{title}</span>
        <span className="pull-meta">
          {title !== name && <span className="pull-repo">{name}</span>}
          {s?.state === "draft" && primary?.label !== "Draft" && <span>Draft</span>}
          <span className={cx("pull-signal", "tone-" + (primary?.tone ?? "neutral"))}>{signal}</span>
          {ci && ci.label !== primary?.label && <span className={cx("pull-signal", "tone-" + ci.tone)}>{ci.label}</span>}
          {threads > 0 && !primary?.label.includes("thread") && <span className="pull-signal tone-warning"><Icon name="message" size={11} />{threads}</span>}
          {s?.additions != null && s.deletions != null && <span className="pull-lines"><b>+{s.additions}</b> −{s.deletions}</span>}
        </span>
      </span>
      <span className="pull-changes"><Icon name="code" size={13} /><span>Changes</span></span>
    </button>
    {itemId && (canWatch || on || pending === "disable") && !watch?.dismissed &&
      <button type="button" className="pull-autofix" role="switch" aria-checked={on} aria-label={`Autofix ${name}`} disabled={pending !== undefined}
        title={hint} onClick={() => update(on ? "disable" : "enable")}><span className="pull-switch" />Autofix</button>}
    {itemId && !on && <button className={cx("pull-hide", watch?.dismissed && "restore")} title={`${hideLabel} this PR`}
      aria-label={`${hideLabel} ${name}`} disabled={!!pending} onClick={() => update("dismiss")}>
      <Icon name={watch?.dismissed ? "eye" : "x"} size={12} />
    </button>}
    {(error || on && (pending || watch?.last)) && <span className={cx("pull-note", error && "text-danger")} role="status" title={error || watch?.last || hint}>
      {error || (pending === "enable" ? "Checking…" : watch?.last)}{!error && !pending && watch?.checked_at && ` · ${timeAgo(watch.checked_at)}`}
    </span>}
  </div>;
}
