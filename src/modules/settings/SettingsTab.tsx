import { SidebarContent } from "../shell/Sidebar";
import { useCallback, useEffect, useMemo, useState, type ComponentType } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { keys } from "../../lib/query";
import { Button, cx } from "../../design/components";
import { Icon } from "../../design/icons";
import { api } from "../../lib/api";
import type { TabConfig } from "../../lib/types";
import { useUpdates } from "../updates/UpdatesBadge";
import { DraftContext } from "./draft";
import { AgentsPage } from "./pages/Agents";
import { AccountPage } from "./pages/Account";
import { BrowserPage } from "./pages/Browser";
import { HubPage } from "./pages/Hub";
import { McpPage } from "./pages/Mcp";
import { RankingPage } from "./pages/Ranking";
import { StoragePage } from "./pages/Storage";
import { UpdatesPage } from "./pages/Updates";

import { useConfig } from "../../lib/hooks";
import { GeneralPage } from "./pages/General";
import "./settings.css";

interface Page {
  id: string;
  label: string;
  icon: string;
  component: ComponentType;
  keywords: string;
  group: number;
  edits?: (c: TabConfig) => unknown;
}

const pages: Page[] = [
  { id: "mcp", label: "MCP server", icon: "terminal", group: 0, component: McpPage, keywords: "tools url token threads coordinator search context retrieval rag" },
  { id: "general", label: "General", icon: "settings", group: 1, component: GeneralPage, keywords: "chat default view interface results transcript brief replies suggestions workflow ideas screenshots autofix pull requests review comments github merge conflicts CI",
    edits: ({ agent: a }) => [a.chat_view, a.brief_replies, a.suggest_replies, a.workflow_ideas, a.autofix] },
  { id: "account", label: "Account", icon: "user", group: 1, component: AccountPage, keywords: "profile name handles role sign in email", edits: c => c.profile },
  { id: "hub", label: "Hub", icon: "cloud", group: 1, component: HubPage, keywords: "sync devices local cloud runner", edits: c => c.hub },
  { id: "agents", label: "Agents", icon: "bot", group: 2, component: AgentsPage, keywords: "model families chat titles sandbox strict mode folder spend budget limits claude codex opencode pi antigravity effort",
    edits: ({ agent: { chat_view, brief_replies, suggest_replies, workflow_ideas, autofix, ...other }, sandbox }) => [other, sandbox] },
  { id: "ranking", label: "Ranking", icon: "filter", group: 2, component: RankingPage, keywords: "queue priority rules decisions ai scoring keys", edits: c => c.ranking },
  { id: "browser", label: "Browser", icon: "globe", group: 2, component: BrowserPage, keywords: "logins cookies approvals ports", edits: c => c.browser },
  { id: "storage", label: "Storage", icon: "folder", group: 3, component: StoragePage, keywords: "disk clean cache attachments checkouts", edits: c => c.storage },
  { id: "updates", label: "Updates", icon: "refresh", group: 3, component: UpdatesPage, keywords: "version licenses install release" },
];

const STORE = "tab.settings-page";
let requested: string | null = null;

/** Opens Settings at a page, from anywhere (e.g. "Set limits" opens Agents). */
export function openSettings(page: string) {
  requested = page;
  window.dispatchEvent(new CustomEvent("tab:open-settings", { detail: page }));
}

function initialPage() {
  if (requested) return requested;
  try {
    return localStorage.getItem(STORE) ?? "general";
  } catch {
    return "general";
  }
}

type DraftEdits = Partial<Omit<TabConfig, "agent">> & { agent?: Partial<TabConfig["agent"]> };

function changedFields<T extends object>(before: T, after: T): Partial<T> {
  const edits: Partial<T> = {};
  for (const k of Object.keys(after) as (keyof T)[]) {
    if (JSON.stringify(before[k]) !== JSON.stringify(after[k])) edits[k] = after[k];
  }
  return edits;
}

export function SettingsTab() {
  const { data: saved, error, refetch } = useConfig();
  const [edits, setEdits] = useState<DraftEdits>({});
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [history, setHistory] = useState(() => ({ ids: [initialPage()], index: 0 }));
  const pageId = history.ids[history.index];
  const qc = useQueryClient();
  const updates = useUpdates();
  const server = useQuery({ queryKey: ["mcp"], queryFn: api.mcpInfo, staleTime: 0 });
  const visit = useCallback((id: string) => {
    setSearch("");
    setHistory(h => h.ids[h.index] === id ? h : { ids: [...h.ids.slice(0, h.index + 1), id], index: h.index + 1 });
  }, []);
  const step = (direction: number) => {
    setSearch("");
    setHistory(h => ({ ...h, index: h.index + direction }));
  };

  useEffect(() => {
    requested = null;
    const open = (e: Event) => { visit((e as CustomEvent<string>).detail); requested = null; };
    window.addEventListener("tab:open-settings", open);
    return () => window.removeEventListener("tab:open-settings", open);
  }, [visit]);

  useEffect(() => {
    try { localStorage.setItem(STORE, pageId); } catch { /* per-viewer convenience only */ }
  }, [pageId]);

  // Let a "Saved." note go after a moment; errors stay until the next change.
  useEffect(() => {
    if (!note?.startsWith("Saved")) return;
    const t = setTimeout(() => setNote(null), 4000);
    return () => clearTimeout(t);
  }, [note]);

  // Only keep fields the person actually edited. An approved MCP change
  // or model switch can arrive while Settings has an unsaved draft.
  const draft = useMemo(() => saved && ({
    ...saved, ...edits, agent: { ...saved.agent, ...edits.agent },
  }), [saved, edits]);
  const ctx = useMemo(() => draft && saved && {
    draft,
    set: (fn: (c: TabConfig) => void) => {
      const next = structuredClone(draft);
      fn(next);
      setEdits({ ...changedFields(saved, next), agent: changedFields(saved.agent, next.agent) });
      setNote(null);
    },
  }, [draft, saved]);

  if (error && !saved) return <div className="page">Couldn’t load settings. <Button onClick={() => void refetch()}>Retry</Button></div>;
  if (!draft || !saved || !ctx) return <div className="page"><div className="skeleton" /></div>;

  const page = pages.find(p => p.id === (pageId === "sandbox" ? "agents" : pageId)) ?? pages.find(p => p.id === "general")!;
  const words = search.trim().toLowerCase().split(/\s+/);
  const matches = pages.filter(p => words.every(w => (p.label.toLowerCase() + " " + p.keywords).includes(w)));
  const changed = (p: Page) => !!p.edits && JSON.stringify(p.edits(draft)) !== JSON.stringify(p.edits(saved));
  const dirty = JSON.stringify(draft) !== JSON.stringify(saved);

  const save = async () => {
    setBusy(true);
    try {
      const c = await api.saveConfig(draft);
      qc.setQueryData(keys.config, c);
      setEdits({});
      setNote("Saved");
    } catch (e) {
      setNote(`Couldn't save: ${e}`);
    } finally {
      setBusy(false);
    }
  };

  const Page = page.component;
  return (
    <div className="settings">
      <SidebarContent>
        <nav className="settings-nav" aria-label="Settings">
          <label className="settings-search">
            <Icon name="search" size={15} />
            <input value={search} aria-label="Search Settings" placeholder="Search Settings" onChange={e => setSearch(e.target.value)}
              onKeyDown={e => {
                if (e.key === "Escape") setSearch("");
                if (e.key === "Enter" && matches.length) visit(matches[0].id);
              }} />
            {search && <button aria-label="Clear search" onClick={() => setSearch("")}><Icon name="x-circle" size={14} /></button>}
          </label>
          <div className="settings-categories">
          {!matches.length && <p className="subtle">No matching settings</p>}
          {matches.map((p, i) => (
            <button key={p.id} data-page={p.id}
              className={cx("settings-nav-item", i > 0 && matches[i - 1].group !== p.group && "group-start", p.id === page.id && "active")}
              aria-current={p.id === page.id ? "page" : undefined} onClick={() => visit(p.id)}>
              <span className="settings-icon"><Icon name={p.icon} size={15} /></span>
              <span className="settings-label">{p.label}
                {p.id === "mcp" && <small>{server.isPending ? "Checking…" : server.data?.url ? "Running" : "Offline"}</small>}
              </span>
              {changed(p) && <span className="settings-nav-dot" title="Unsaved changes" />}
              {p.id === "updates" && updates.length > 0 && <span className="settings-nav-badge" title={`${updates.join(" and ")} available`}>{updates.length}</span>}
            </button>
          ))}
          </div>
        </nav>
      </SidebarContent>
      <header className="settings-toolbar" data-tauri-drag-region>
        <div className="settings-history">
          <button aria-label="Back" disabled={history.index === 0} onClick={() => step(-1)}><Icon name="chevron-right" size={17} /></button>
          <button aria-label="Forward" disabled={history.index === history.ids.length - 1} onClick={() => step(1)}><Icon name="chevron-right" size={17} /></button>
        </div>
        <h1 data-tauri-drag-region>{page.label}</h1>
      </header>
      <div className="settings-body" key={page.id}>
        <div className="settings-page" inert={busy}>
          <DraftContext.Provider value={ctx}>
            <Page />
          </DraftContext.Provider>
        </div>
        {(dirty || note) && (
          <div className={cx("settings-savebar", !dirty && "quiet")} role="status">
            <span>{note ?? "You have unsaved changes."}</span>
            {dirty && (
              <div className="settings-savebar-actions">
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => { setEdits({}); setNote(null); }}>Discard</Button>
                <Button size="sm" variant="primary" disabled={busy} onClick={() => void save()}>{busy ? "Saving…" : "Save changes"}</Button>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
