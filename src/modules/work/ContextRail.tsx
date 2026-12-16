import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cx } from "../../design/components";
import { FilePreview } from "../../design/FileStage";
import { Icon } from "../../design/icons";
import { api } from "../../lib/api";
import { useItemContext } from "../../lib/hooks";
import { openLink, parseLink } from "../../lib/links";
import { useStage } from "../../lib/stage";
import { keys } from "../../lib/query";
import type { Chat, ContextEntry, QueueItem } from "../../lib/types";
import { EntryCard, IconButton, ItemCard, sameLink } from "./ContextCards";
import { foldedTexts } from "./Chat";
import { chatHighlights, type ChatJump } from "./chatResults";
import { useReviewLink } from "./PullChanges";
import "./context.css";

const href = (e: ContextEntry) => e.url ?? e.ref_item?.url;

export function useContextEntries(item: QueueItem) {
  const { data, isLoading, isError } = useItemContext(item.id);
  return useMemo(() => {
    const entries = (data?.entries ?? []).filter(e =>
      e.ref_item?.id !== item.id && !(item.url && href(e) && sameLink(href(e)!, item.url)));
    const attached = entries.filter(e => e.section === "context").sort((a, b) => Number(b.pinned) - Number(a.pinned));
    const found = entries.filter(e => e.section === "found");
    const related = (data?.related ?? []).filter(r => r.id !== item.id && !entries.some(e => e.ref_item?.id === r.id));
    return { attached, found, related, isLoading, isError };
  }, [data, item.id, item.url, isLoading, isError]);
}

const jumpLabels = {
  questions: ["Question", "message"], decisions: ["Decision", "check"],
  pull: ["Pull request", "git-pull-request"], blockers: ["Needs attention", "alert"], html: ["Prototype", "globe"],
};

function Section({ title, count, icon, hint, children, collapsed, searching }: {
  title: string; count: number; icon: string; hint?: string; children: ReactNode; collapsed?: boolean; searching: boolean;
}) {
  const [folded, setFolded] = useState(!!collapsed);
  if (!count) return null;
  const open = searching || !folded;
  return <section className="ctx-rail-group">
    <button className="ctx-rail-head ctx-rail-toggle" title={hint} aria-expanded={open}
      disabled={searching} onClick={() => setFolded(!folded)}>
      <Icon name={icon} size={13} />{title}<span className="ctx-count">{count}</span>
      {!searching && <Icon name="chevron-down" size={12} className="ctx-chevron" />}
    </button>
    {open && children}
  </section>;
}

function webAddress(text: string) {
  try {
    const url = new URL(text);
    if (/^https?:$/.test(url.protocol) && !url.username && !url.password) return url.href;
  } catch { /* queue search */ }
}

/** Search locally within an item. Search the wider queue only when the
 * person switches to Add. Merely visiting a result never attaches it. */
export function ContextRail({ item, onSelect, onClose, chat, onJump, inline, overlay }: {
  item: QueueItem; onSelect: (id: string) => void; onClose: () => void; chat?: Chat;
  onJump?: (jump: ChatJump) => void; inline?: boolean; overlay?: boolean;
}) {
  const qc = useQueryClient();
  const stage = useStage();
  const review = useReviewLink();
  const { attached, found, related, isLoading, isError } = useContextEntries(item);
  const [q, setQ] = useState("");
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [more, setMore] = useState(false);
  const [allFiles, setAllFiles] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLElement>(null);
  const term = q.trim();
  const searching = !!term;
  const words = term.toLowerCase().split(/\s+/);
  const matches = (...values: unknown[]) => {
    const text = values.join(" ").toLowerCase();
    return words.every(w => text.includes(w));
  };
  const address = webAddress(term);
  const [query, setQuery] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => setQuery(adding && !address ? term : ""), 180);
    return () => clearTimeout(timer);
  }, [term, adding, address]);
  const search = useQuery({
    queryKey: ["context-search", query], staleTime: 0, enabled: adding && !!query && query === term,
    queryFn: () => api.searchItems(query, ["open", "snoozed", "done"]),
  });
  const highlights = useMemo(() => {
    const messages = chat?.messages ?? [];
    return chatHighlights(messages, foldedTexts(messages, !!chat?.running));
  }, [chat?.messages, chat?.running]);
  const jumps = highlights.jumps.filter(j => matches(j.text, ...jumpLabels[j.kind]));
  const links = highlights.links.filter(url => matches(url, parseLink(url)?.title) &&
    ![item.url, ...attached.map(href)].some(u => u && sameLink(u, url)));
  const files = (stage?.files ?? []).filter(f => matches(f.path)).reverse();
  const matchEntry = (e: ContextEntry) => matches(e.title, e.summary, href(e), e.ref_item?.actor,
    e.ref_item?.title, e.ref_item?.context, e.ref_item?.kind, parseLink(href(e))?.title, e.pinned ? "pinned" : "");
  const sources = attached.filter(matchEntry);
  const suggestions = found.filter(matchEntry);
  const items = related.filter(r => matches(r.title, r.context, r.actor, r.kind, r.url));
  const results = query === term ? (search.data ?? []).filter(r => r.id !== item.id &&
    !attached.some(e => e.ref_item?.id === r.id)).slice(0, 12) : [];
  const change = async (action: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await action();
      await qc.invalidateQueries({ queryKey: keys.context(item.id) });
      if (adding) { setAdding(false); setQ(""); }
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  const add = (title: string, ref?: QueueItem, url?: string) => {
    const existing = found.find(e => (ref && e.ref_item?.id === ref.id) || (url && href(e) && sameLink(href(e)!, url)));
    void change(() => existing ? api.contextUpdate(existing.id, { section: "context" }) :
      api.contextAdd(item.id, { section: "context", ref_item_id: ref?.id, url, title, added_by: "user" }));
  };
  const source = (e: ContextEntry) => <EntryCard key={e.id} entry={e} onSelect={onSelect}>
    {e.section === "context"
      ? <IconButton icon="pin" label={e.pinned ? "Unpin" : "Pin"} active={e.pinned}
          onClick={() => change(() => api.contextUpdate(e.id, { pinned: !e.pinned }))} />
      : <IconButton icon="plus" label="Add to context" onClick={() => change(() => api.contextUpdate(e.id, { section: "context" }))} />}
    <IconButton icon="x" label={e.section === "context" ? "Remove" : "Dismiss"} onClick={() => change(() => api.contextRemove(e.id))} />
  </EntryCard>;
  const empty = !sources.length && !suggestions.length && !items.length && !files.length && !jumps.length && !links.length;
  const duplicate = address && [item.url, ...attached.map(href)].some(u => u && sameLink(u, address));
  const toggleAdd = () => { setAdding(!adding); setQ(""); setError(""); input.current?.focus(); };

  return <aside className={cx("ctx-rail", inline && "inline", overlay && "overlay")} aria-label="Item context" ref={root}
    onKeyDown={e => {
      if (e.nativeEvent.isComposing) return;
      // Queue shortcuts should not fire while moving between context rows.
      e.stopPropagation();
      if (e.key === "Escape") {
        e.preventDefault();
        if (q) { setQ(""); input.current?.focus(); }
        else if (adding) toggleAdd();
        else onClose();
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp" || (e.key === "Enter" && e.target === input.current && searching)) {
        e.preventDefault();
        const choices = Array.from(root.current!.querySelectorAll<HTMLButtonElement>(".ctx-content :is(.cc-title, .ctx-jump, .rail-file):enabled"));
        if (e.key === "Enter") { choices[0]?.click(); return; }
        const i = choices.indexOf(e.target as HTMLButtonElement);
        const next = i + (e.key === "ArrowDown" ? 1 : -1);
        (choices[next] ?? input.current)?.focus();
      }
    }}>
    <div className="ctx-find">
      <label><Icon name="search" size={14} />
        <input ref={input} autoFocus={overlay || inline} aria-label={adding ? "Add context" : "Search context"}
          placeholder={adding ? "Queue item or URL" : "Search context"} value={q} onChange={e => setQ(e.target.value)} />
      </label>
      <IconButton icon={adding ? "undo" : "plus"} active={adding} label={adding ? "Cancel adding" : "Add context"} onClick={toggleAdd} />
      <IconButton icon="x" label="Close context" onClick={onClose} />
    </div>
    <div className="ctx-content" aria-busy={busy}>
      {error && <p role="alert">{error}</p>}
      {adding ? <>
        <p className="subtle">Attach a source to share it with the agent.</p>
        {address ? <button className="ctx-jump" disabled={!!duplicate || busy} onClick={() => add(address, undefined, address)}>
          <Icon name="link" size={14} /><span>{duplicate ? "Already attached" : `Add ${address}`}</span>
        </button> : <>
          {results.map(r => <button className="ctx-jump" key={r.id} onClick={() => add(r.title, r)}>
            <Icon name="plus" size={14} /><span>{r.title}<small>{[r.context, r.actor, r.state].filter(Boolean).join(" · ")}</small></span>
          </button>)}
          {searching && !results.length && <p className="subtle">{query !== term || search.isLoading ? "Searching…" : search.isError ? "Couldn’t search the queue." : "No other items found."}</p>}
        </>}
      </> : <>
        {isError && <p role="alert">Couldn’t load attached sources.</p>}
        {empty && !isLoading && <p className="subtle">{searching ? "No matches in this item." : "Use + to attach a queue item or link. Files and decisions from the chat will appear here."}</p>}
        <Section title="Shared with agent" icon="pin" count={sources.length} searching={searching}>
          <div className="cc-list">{sources.map(source)}</div>
        </Section>
        <Section title="In this chat" icon="message" count={jumps.length} searching={searching}>
          <div>
            {(searching || more ? jumps : jumps.slice(0, 4)).map((j, i) =>
              <button key={i} className={cx("ctx-jump", j.kind)} onClick={() => onJump?.({ ...j })} title={j.text}>
                <Icon name={jumpLabels[j.kind][1]} size={14} />
                <span><small>{jumpLabels[j.kind][0]}</small>{j.text}</span>
              </button>)}
            {!searching && jumps.length > 4 && <button className="rail-files-more" onClick={() => setMore(!more)}>{more ? "Show less" : `Show ${jumps.length - 4} earlier`}</button>}
          </div>
        </Section>
        <Section title="Files" icon="files" count={files.length} searching={searching}>
          <div className="rail-files">
            {(searching || allFiles ? files : files.slice(0, 3)).map((f, i) => (
              <button key={f.path} className={cx("rail-file", stage?.updated.has(f.path) && "fresh")} title={f.path} onClick={() => stage?.open(files, i)}>
                <FilePreview path={f.path} size="sm" />
                <span className="rail-file-text"><span className="rail-file-name">{f.name}</span>
                  <span className="subtle">{stage?.updated.has(f.path) ? "Updated just now" : f.original ? "Edited by the agent" : f.from === "you" ? "You attached" : "From the agent"}</span>
                </span>
              </button>
            ))}
            {!searching && files.length > 3 && <button className="rail-files-more" onClick={() => setAllFiles(!allFiles)}>{allFiles ? "Show less" : `Show ${files.length - 3} more`}</button>}
          </div>
        </Section>
        <Section title="Links from chat" icon="link" count={links.length} searching={searching}>
          <div>{links.map(url => {
            const link = parseLink(url);
            return <button className="ctx-jump" key={url} title={url} onClick={e => review(url, e) || openLink(url, e)}>
              <Icon name={link?.icon ?? "link"} size={14} /><span>{link?.title ?? url}</span>
            </button>;
          })}</div>
        </Section>
        <Section title="Suggested" icon="sparkles" count={items.length + suggestions.length} searching={searching}
          collapsed={!!sources.length || !!jumps.length} hint="Suggestions from the agent and related items">
          <div className="cc-list">
            {suggestions.map(source)}
            {items.map(r => <ItemCard key={r.id} item={r} note="Related" onOpen={() => onSelect(r.id)}>
              <IconButton icon="plus" label="Add to context" onClick={() => add(r.title, r)} />
            </ItemCard>)}
          </div>
        </Section>
      </>}
    </div>
  </aside>;
}
