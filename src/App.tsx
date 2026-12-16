import { setReviewsOpener } from "./modules/github/pulls";
import { BrowserDock } from "./design/BrowserDock";
import { ImageViewer } from "./design/ImageViewer";
import { ConfirmDialog } from "./design/ConfirmDialog";
import { DropOverlay } from "./modules/work/DropZone";
import { useCallback, useEffect, useEffectEvent, useState } from "react";
import { editing, modalOpen, navigateControls } from "./design/keyboard";
import { Icon } from "./design/icons";
import { TabMark } from "./design/brands";
import { cx } from "./design/components";
import { ErrorBoundary } from "./design/ErrorBoundary";
import { AppProvider, useApp } from "./lib/app-context";
import { useAgentActivity, useConfig } from "./lib/hooks";
import { setHere } from "./lib/nav";
import { QueryProvider } from "./lib/query";
import { Onboarding } from "./modules/onboarding/Onboarding";
import { tabs } from "./modules/registry";
import { UsageMeter } from "./modules/usage/UsageMeter";
import { DoneOffer } from "./modules/work/DoneOffer";
import { UpdatesBadge } from "./modules/updates/UpdatesBadge";
import { openSettings } from "./modules/settings/SettingsTab";
import { os, SidebarStatus, WindowButtons } from "./modules/shell/AppHeader";
import { CommandPalette, type Command } from "./modules/shell/CommandPalette";
import { SidebarGrip, SidebarSlot, useQueueWidth, WorkAction } from "./modules/shell/Sidebar";
import { inTauri } from "./lib/api";
import { browserStore, setBrowserExpanded } from "./lib/browser";

export default function App() {
  return (
    <QueryProvider>
      <AppProvider>
        <ErrorBoundary label="tab">
          <Shell />
          <ImageViewer />
          <ConfirmDialog />
        </ErrorBoundary>
      </AppProvider>
    </QueryProvider>
  );
}

function Shell() {
  const { connectors } = useApp();
  const { data: config } = useConfig();
  const visible = tabs.filter((t) => !t.when || t.when(connectors));
  const [active, setActive] = useState(() => new URLSearchParams(location.search).get("tab") ?? tabs[0].id);
  const [sidebar, setSidebar] = useState<HTMLDivElement | null>(null);
  const [width, setWidth] = useQueueWidth();
  const [collapsed, setCollapsed] = useState(() => {
    try { return localStorage.getItem("tab.sidebarHidden") === "true"; }
    catch { return false; }
  });
  const [palette, setPalette] = useState(false);
  const [workAction, setWorkAction] = useState<"new" | "search" | null>(null);
  const [onboarding, setOnboarding] = useState(false);
  const tab = visible.find((t) => t.id === active) ?? visible[0];

  useEffect(() => {
    if (config && !config.onboarded && new URLSearchParams(location.search).get("onboarding") !== "skip") setOnboarding(true);
  }, [config]);

  const navigate = useCallback((id: string) => {
    if (browserStore.get().expanded) setBrowserExpanded(false);
    setActive(id);
  }, []);

  useEffect(() => {
    const work = () => navigate("work");
    const show = (e: Event) => navigate((e as CustomEvent<string>).detail);
    window.addEventListener("tab:open-item", work);
    window.addEventListener("tab:show", show);
    return () => {
      window.removeEventListener("tab:open-item", work);
      window.removeEventListener("tab:show", show);
    };
  }, [navigate]);

  // So a view opened from a link knows where to go back to.
  useEffect(() => setHere({ tab: tab.id }), [tab.id]);

  // GitHub PR links open in Reviews while that tab is available.
  const reviews = visible.some((t) => t.id === "reviews");
  useEffect(() => {
    setReviewsOpener(reviews ? () => navigate("reviews") : null);
    return () => setReviewsOpener(null);
  }, [reviews, navigate]);

  useEffect(() => {
    const settings = () => navigate("settings");
    window.addEventListener("tab:open-settings", settings);
    return () => window.removeEventListener("tab:open-settings", settings);
  }, [navigate]);

  useEffect(() => {
    const open = () => setOnboarding(true);
    window.addEventListener("tab:onboarding", open);
    return () => window.removeEventListener("tab:onboarding", open);
  }, []);

  useEffect(() => {
    try { localStorage.setItem("tab.sidebarHidden", String(collapsed)); } catch { /* session only */ }
    if (!collapsed) sidebar?.querySelector('.queue-list [aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [collapsed, sidebar]);

  const mod = os === "macos" ? "⌘" : "Ctrl+";
  const work = (action: "new" | "search") => {
    navigate("work");
    if (action === "search") setCollapsed(false);
    setWorkAction(action);
  };
  const commands: Command[] = [
    { id: "new", label: "New chat", icon: "compose", shortcut: mod + "N", run: () => work("new") },
    { id: "search", label: "Search queue", icon: "search", shortcut: "/", run: () => work("search") },
    { id: "sidebar", label: collapsed ? "Show sidebar" : "Hide sidebar", icon: "panel-left", shortcut: mod + "/", run: () => setCollapsed((v) => !v) },
    ...visible.map((t) => ({
      id: t.id, label: t.label, icon: t.icon, shortcut: t.shortcut ? mod + t.shortcut : t.id === "settings" ? mod + "," : undefined,
      run: () => navigate(t.id),
    })),
  ];

  const run = useEffectEvent((id: string) => {
    if (onboarding || (!palette && modalOpen())) return;
    if (id === "palette") setPalette((v) => !v);
    else {
      setPalette(false);
      commands.find((c) => c.id === id)?.run();
    }
  });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.altKey) return;
      const key = e.key.toLowerCase();
      let id: string | undefined;
      if (e.metaKey || e.ctrlKey) {
        if (e.shiftKey) id = key === "p" ? "palette" : undefined;
        else id = ({ k: "palette", n: "new", "/": "sidebar", ",": "settings" } as Record<string, string>)[key]
          ?? tabs.find((t) => t.shortcut === key)?.id;
      } else if (key === "/" && tab.id === "work" && !editing(e.target) && !document.querySelector('[role="menu"]')) {
        id = "search";
      }
      if (id) {
        e.preventDefault();
        if (!e.repeat) run(id);
      }
    };
    document.addEventListener("keydown", navigateControls);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", navigateControls);
      window.removeEventListener("keydown", onKey);
    };
  }, [tab.id]);
  useEffect(() => {
    if (!inTauri || os !== "macos") return;
    const listener = import("@tauri-apps/api/event").then(({ listen }) => listen<string>("tab://menu", (e) => run(e.payload)));
    return () => { void listener.then((off) => off()); };
  }, []);

  const navButton = (t: (typeof tabs)[number]) => {
    const shortcut = commands.find((c) => c.id === t.id)?.shortcut;
    return (
      <button key={t.id} className={cx("nav-item", t.id === tab.id && "active")} aria-current={t.id === tab.id ? "page" : undefined} aria-label={t.footer ? t.label : undefined}
        onClick={() => navigate(t.id)} title={shortcut ? `${t.label} (${shortcut})` : t.label}>
        <span className="nav-icon">
          {t.id === "work" ? <TabMark size={19} /> : <Icon name={t.icon} size={16} />}
          {t.id === "work" && <AgentBadge />}
          {t.id === "settings" && <UpdatesBadge onOpen={() => openSettings("updates")} />}
        </span>
        {!t.footer && <><span>{t.label}</span><kbd>{shortcut}</kbd></>}
      </button>
    );
  };

  const Active = tab.component;
  const toggleTitle = `${collapsed ? "Show" : "Hide"} sidebar (${mod}/)`;
  return (
    <div className={cx("shell", "os-" + os, collapsed && "collapsed")} data-tab={tab.id}
      style={{ "--queue-width": `${width}px` } as React.CSSProperties}>
      <header className="app-header" data-tauri-drag-region inert={onboarding}>
        <button className="shell-tool" title={toggleTitle} aria-label={toggleTitle} aria-expanded={!collapsed}
          aria-controls="sidebar" onClick={() => setCollapsed(!collapsed)}><Icon name="panel-left" size={17} /></button>
        {collapsed && <span className="app-header-title" data-tauri-drag-region>{tab.label}</span>}
        <div className="app-header-gap" data-tauri-drag-region />
        <button className="shell-tool" title={`Command palette (${os === "macos" ? "⇧⌘P" : "Ctrl+Shift+P"})`}
          aria-label="Command palette" onClick={() => setPalette(true)}><Icon name="command" /></button>
        <button className="shell-tool" title={`New chat (${mod}N)`} aria-label="New chat" onClick={() => work("new")}><Icon name="compose" size={17} /></button>
        {os === "windows" && <WindowButtons />}
      </header>
      <aside className="nav" id="sidebar" hidden={collapsed} inert={onboarding}>
        <nav className="nav-group" aria-label="Workspace">{visible.filter((t) => !t.footer).map(navButton)}</nav>
        <div className="nav-content" ref={setSidebar} onClickCapture={() => {
          if (browserStore.get().expanded) setBrowserExpanded(false);
        }} />
        <div className="nav-footer">
          <UsageMeter onSettings={() => openSettings("agents")} />
          <nav className="nav-group" aria-label="Manage">{visible.filter((t) => t.footer).map(navButton)}</nav>
          <SidebarStatus />
        </div>
        {tab.id === "work" && <SidebarGrip value={width} onResize={setWidth} />}
      </aside>
      <main className="main" inert={onboarding}>
        <div className="main-body">
          <SidebarSlot.Provider value={sidebar}>
            <WorkAction.Provider value={workAction && { type: workAction, handled: () => setWorkAction(null) }}>
              <ErrorBoundary key={tab.id} label={tab.label}>
                <Active />
              </ErrorBoundary>
            </WorkAction.Provider>
          </SidebarSlot.Provider>
        </div>
      </main>
      <BrowserDock />
      <DropOverlay />
      <DoneOffer />
      {onboarding && <Onboarding onClose={() => setOnboarding(false)} />}
      {palette && <CommandPalette commands={commands} close={() => setPalette(false)} />}
    </div>
  );
}

/** On Work: how many agents need the person (amber) or are working (pulse). */
function AgentBadge() {
  const activity = useAgentActivity();
  const all = [...activity.values()];
  const needs = all.filter((a) => a.status === "needs_input").length;
  const working = all.filter((a) => a.status === "working").length;
  if (needs) return <span className="nav-badge needs" title={`${needs} agent${needs > 1 ? "s" : ""} need${needs > 1 ? "" : "s"} you`}>{needs}</span>;
  if (working) return <span className="nav-badge working" title={`${working} agent${working > 1 ? "s" : ""} working`} />;
  return null;
}
