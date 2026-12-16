import { useReviewLink } from "./PullChanges";
import { useState } from "react";
import { Badge, ScorePill, cx } from "../../design/components";
import { Blocks } from "../../design/blocks";
import { Brand, SourceGlyph, brandFor } from "../../design/brands";
import { Icon } from "../../design/icons";
import { StatusIcon } from "../../design/StatusIcon";
import { openLink, parseLink, type LinkPreview } from "../../lib/links";
import { useLinkPreview } from "../../lib/linkPreview";
import { useApp } from "../../lib/app-context";
import { timeAgo, timeUntil } from "../../lib/format";
import { usePreview } from "../../lib/hooks";
import type { ContextEntry, QueueItem, Status } from "../../lib/types";

/** Two links to the same thing, ignoring query, fragment and subpages like a PR's /files. */
export function sameLink(a: string, b: string) {
  const c = (u: string) => parseLink(u)?.canonical ?? u.split(/[?#]/)[0].replace(/\/$/, "");
  return c(a) === c(b);
}

export function IconButton({ icon, label, onClick, active }: { icon: string; label: string; onClick: () => void; active?: boolean }) {
  return (
    <button className={cx("icon-btn", active && "active")} title={label} aria-label={label} onClick={onClick}>
      <Icon name={icon} size={14} />
    </button>
  );
}

const urgencyLabel: Record<string, Status> = {
  now: { label: "Now", tone: "danger", icon: "zap" },
  today: { label: "Today", tone: "warning", icon: "clock" },
  this_week: { label: "This week", tone: "info", icon: "clock" },
  whenever: { label: "Whenever", tone: "neutral", icon: "dot" },
};

/**
 * A direct context entry, in the bar above the chat so it's one click away:
 * what it is, a short name and one status badge.
 */
/** The product mark for a chip: the link's module, else the item's source. */
function brandOf(link: { kind: string; source: string } | null, item: QueueItem | null | undefined) {
  if (link) return brandFor(link.kind, link.source);
  return item ? brandFor(item.kind, item.source) : null;
}

export function ContextChip({ entry: e, onSelect }: { entry: ContextEntry; onSelect: (id: string) => void }) {
  const { kind } = useApp();
  const url = e.url ?? e.ref_item?.url;
  const { link, sum } = useLinkPreview(url);
  const item = e.ref_item;
  const k = item ? kind(item.kind) : null;
  const ref = link?.title.split(" ").pop() ?? "";
  const name = sum?.title ? `${ref.startsWith("#") ? `${ref} ` : ""}${sum.title}` : item?.title ?? (link && (!e.title || e.title === e.url) ? link.title : e.title);
  const status = sum ? sum.status ?? null : item ? statusOf(item) : null;
  const review = useReviewLink();
  const open = () => {
    if (review(url) || link?.open?.()) return;
    if (item) return onSelect(item.id);
    if (url) void openLink(url);
  };
  return (
    <button className="ctx-pill" onClick={open} title={[link?.label ?? k?.label, name, status?.label].filter(Boolean).join(" · ")}>
      <span className="ctx-pill-mark">{brandOf(link, item) ? <Brand name={brandOf(link, item)!} size={14} /> : <Icon name={link?.icon ?? k?.icon ?? "link"} size={13} />}</span>
      <span className="ctx-pill-name">{name}</span>
      {status && <Badge tone={status.tone}>{status.label}</Badge>}
    </button>
  );
}

function statusOf(item: QueueItem): Status | null {
  const pr = (item.metadata as { pr_state?: string } | null)?.pr_state;
  if (pr === "draft") return { label: "Draft", tone: "neutral", icon: "git-pull-request-draft" };
  if (item.state === "done") return { label: "Done", tone: "success", icon: "check-circle" };
  if (item.state === "snoozed") return { label: item.snoozed_until ? `Snoozed ${timeUntil(item.snoozed_until)}` : "Snoozed", tone: "neutral", icon: "clock" };
  if (pr === "open") return { label: "Open", tone: "success", icon: "git-pull-request" };
  const u = item.ranking?.urgency;
  return u ? urgencyLabel[u] ?? null : null;
}

/**
 * One line of context: what it is, its title, where it's from, its status.
 * Click the title to open it; expand for the rich preview.
 */
/** The hover card under a status: who and when, then the connector's facts (checks, review, merge). */
function previewDetails(sum: LinkPreview | null | undefined) {
  if (!sum) return null;
  const meta = [sum.author && `by ${sum.author}`, sum.updated_at && `updated ${timeAgo(sum.updated_at)}`].filter(Boolean).join(" · ");
  return (
    <>
      {meta && <span className="link-card-meta">{meta}</span>}
      {!!sum.facts?.length && <dl className="link-card-facts">{sum.facts.map(([k, v]) => <div key={k}><dt>{k}</dt><dd>{v}</dd></div>)}</dl>}
    </>
  );
}

function Card({ glyph, type, title, subtitle, status, statusDetails, note, pinned, onOpen, actions, details }: {
  glyph: React.ReactNode;
  type: string;
  title: string;
  subtitle?: string | null;
  status?: Status | null;
  statusDetails?: React.ReactNode;
  note?: string | null;
  pinned?: boolean;
  onOpen?: () => void;
  actions?: React.ReactNode;
  details?: () => React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className={cx("cc", pinned && "pinned", open && "open")}>
      <div className={cx("cc-row", onOpen && "clickable")} onClick={onOpen ? (e) => { if (!(e.target as HTMLElement).closest("button, .cc-actions")) onOpen(); } : undefined}>
        {glyph}
        <div className="cc-main">
          <div className="cc-top">
            <span className="cc-type">{type}</span>
            {onOpen ? <button type="button" className="cc-title" title={title} onClick={onOpen}>{title}</button> : <span className="cc-title" title={title}>{title}</span>}
          </div>
          {(subtitle || note) && <div className="cc-sub">{[note, subtitle].filter(Boolean).join(" · ")}</div>}
        </div>
        {status && <StatusIcon status={status} details={statusDetails} />}
        <div className="cc-actions">
          {pinned && <Icon name="pin" size={12} />}
          {details && <IconButton icon="chevron-down" label={open ? "Hide details" : "Details"} active={open} onClick={() => setOpen((v) => !v)} />}
          {actions}
        </div>
      </div>
      {open && details && <div className="cc-details">{details()}</div>}
    </div>
  );
}

export function ItemCard({ item, note, onOpen, pinned, summary, noDetails, children }: { item: QueueItem; note?: string; onOpen?: () => void; pinned?: boolean; summary?: string | null; noDetails?: boolean; children?: React.ReactNode }) {
  const { kind } = useApp();
  const k = kind(item.kind);
  return (
    <Card
      glyph={<SourceGlyph kind={item.kind} source={item.source} icon={k.icon} tone={k.tone} size={22} />}
      type={k.label}
      title={item.title}
      subtitle={[item.actor, item.context, timeAgo(item.occurred_at)].filter(Boolean).join(" · ")}
      note={summary ?? note}
      status={statusOf(item)}
      statusDetails={item.ranking?.reason && <span className="link-card-meta">{item.ranking.reason}</span>}
      pinned={pinned}
      onOpen={onOpen}
      actions={children}
      details={noDetails ? undefined : () => <ItemDetails item={item} />}
    />
  );
}

function ItemDetails({ item }: { item: QueueItem }) {
  const { data: preview } = usePreview(item.id);
  const r = item.ranking;
  return (
    <>
      {r && (
        <div className="why-math">
          <ScorePill score={r.score} urgency={r.urgency} />
          <span>{r.reason}</span>
        </div>
      )}
      <Blocks blocks={preview?.blocks.length ? preview.blocks : item.blocks} />
    </>
  );
}

export function EntryCard({ entry: e, onSelect, children }: { entry: ContextEntry; onSelect: (id: string) => void; children: React.ReactNode }) {
  // A PR link opens the review workspace even when it's also a queue item.
  const review = useReviewLink();
  const url = e.url ?? e.ref_item?.url;
  const opener = parseLink(url)?.open;
  const { link, sum } = useLinkPreview(e.ref_item ? null : e.url);
  if (e.ref_item)
    return (
      <ItemCard item={e.ref_item} pinned={e.pinned} summary={e.summary} note={e.added_by === "agent" ? "Found by agent" : undefined} onOpen={() => review(url) || opener?.() || onSelect(e.ref_item!.id)}>
        {children}
      </ItemCard>
    );
  let host = "";
  try {
    host = e.url ? new URL(e.url).host.replace(/^www\./, "") : "";
  } catch {
    host = e.url ?? "";
  }
  // A link a module understands shows as what it is: a GitHub PR, not "Link".
  const bare = !e.title || e.title === e.url;
  // "#968 · Retry webhooks" from GitHub, else the link's own title.
  const ref = link?.title.split(" ").pop() ?? "";
  const title = sum?.title ? `${ref.startsWith("#") ? `${ref} · ` : ""}${sum.title}` : link && bare ? link.title : e.title;
  const subtitle = link
    ? [sum?.title || !bare ? link.title.replace(/ [#@] ?\S+$/, "") : host, sum?.author && `by ${sum.author}`, sum?.updated_at && timeAgo(sum.updated_at)].filter(Boolean).join(" · ")
    : host;
  return (
    <Card
      glyph={link ? <SourceGlyph kind={link.kind} source={link.source} icon={link.icon} size={22} /> : <span className="source-glyph tone-neutral" style={{ width: 22, height: 22 }}><Icon name="link" size={12} /></span>}
      type={link?.label ?? "Link"}
      title={title}
      subtitle={subtitle}
      status={sum?.status ?? null}
      statusDetails={previewDetails(sum)}
      note={e.summary}
      pinned={e.pinned}
      onOpen={e.url ? () => review(e.url) || openLink(e.url!) : undefined}
      actions={children}
    />
  );
}
