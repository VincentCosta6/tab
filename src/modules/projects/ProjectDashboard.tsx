import { lazy, Suspense, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { SourceGlyph } from "../../design/brands";
import { Badge, Button, StatusDot, cx } from "../../design/components";
import { Icon } from "../../design/icons";
import { api } from "../../lib/api";
import { useApp } from "../../lib/app-context";
import { timeAgo } from "../../lib/format";
import { useAgentActivity } from "../../lib/hooks";
import { keys } from "../../lib/query";
import type { Project, ProjectRepo, ProjectRun, QueueItem } from "../../lib/types";
import { actOnItem, type ItemAction } from "../work/optimistic";
import { SnoozeMenu } from "../work/SnoozeMenu";
import { useContextStatus, useSeen } from "../work/taskStatus";
import { projectPulls, workState, type ProjectPull } from "./projectStatus";
import { ProjectRunRow, runLabel, runNeedsAttention, runWorking, useProjectRuns } from "./ProjectWorkflows";

const Review = lazy(() => import("../github/review/Workspace"));
type View = "attention" | "working" | "pulls" | "work";

function WorkRow({ entry, onOpen }: { entry: ReturnType<typeof workState>; onOpen: (id: string) => void }) {
  const { item, look, needsInput } = entry;
  const { kind } = useApp();
  const qc = useQueryClient();
  const [menu, setMenu] = useState<"above" | "below" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const act = async (action: ItemAction) => {
    setMenu(null);
    setBusy(true);
    setError("");
    try {
      if (await actOnItem(qc, item, action)) await qc.invalidateQueries({ queryKey: keys.projectItems(item.project_id!) });
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  const info = [item.actor, item.context].filter(Boolean).join(" · ") || kind(item.kind).label;
  return (
    <div>
      <div className="pj-work">
        <button className="pj-line" onClick={() => onOpen(item.id)} title={item.title}>
          <SourceGlyph kind={item.kind} source={item.source} icon={kind(item.kind).icon} size={27} />
          <span className="pj-copy"><strong>{item.title}</strong><small>{info} · {timeAgo(entry.agent?.updated_at ?? item.occurred_at)}</small></span>
          <Badge tone={look.tone}>{look.label}</Badge>
        </button>
        {needsInput && <Button size="sm" variant="ghost" icon="message" onClick={() => onOpen(item.id)}>{entry.awaitingReply ? "Reply" : "Open"}</Button>}
        <span className="menu-anchor">
          <button className="icon-btn" title="Snooze" aria-label={`Snooze ${item.title}`} aria-haspopup="menu" aria-expanded={!!menu} disabled={busy}
            onClick={(e) => {
              const bottom = e.currentTarget.getBoundingClientRect().bottom;
              setMenu(menu ? null : window.innerHeight - bottom < 155 ? "above" : "below");
            }}><Icon name="clock" size={14} /></button>
          {menu && <SnoozeMenu style={menu === "above" ? { right: 0, bottom: "calc(100% + 4px)", top: "auto" } : { right: 0 }} onClose={() => setMenu(null)} onPick={(snooze) => void act({ snooze })} />}
        </span>
        <button className="icon-btn" title="Mark done" aria-label={`Mark ${item.title} done`} disabled={busy} onClick={() => void act("done")}><Icon name="check" size={15} /></button>
      </div>
      {error && <p role="alert" className="pj-dash-note text-danger">{error}</p>}
    </div>
  );
}

function PullRow({ pull, onOpen }: { pull: ProjectPull; onOpen: (p: ProjectPull) => void }) {
  return (
    <button className="pj-line" onClick={() => onOpen(pull)} title={`Review ${pull.repo}#${pull.number} · ${pull.title}`}>
      <span className="pj-symbol tone-accent"><Icon name="git-pull-request" size={15} /></span>
      <span className="pj-copy"><strong>{pull.title}</strong><small>{pull.repo} #{pull.number}</small></span>
      <Badge tone={pull.status.tone}>{pull.status.label}</Badge>
      <Icon name="chevron-right" size={13} />
    </button>
  );
}

export function ProjectOverview({ project, items, repos, onThread, onNewThread, onQueue, onCoordinator, onWorkflows }: {
  project: Project; items: QueueItem[]; repos: ProjectRepo[];
  onThread: (id: string) => void; onNewThread: () => void; onQueue: () => void; onCoordinator: () => void; onWorkflows: (runId?: string) => void;
}) {
  const { connectors } = useApp();
  const qc = useQueryClient();
  const activity = useAgentActivity();
  const seen = useSeen();
  const open = items.filter((i) => i.state === "open");
  const context = useContextStatus(open.map((i) => i.id), { readOnly: true });
  const history = useProjectRuns(project.id);
  const runs = history.data ?? [];
  const mine = useQuery({
    queryKey: ["github", "my-pulls"], queryFn: api.githubMyPulls, staleTime: 60_000, refetchInterval: 120_000,
    enabled: !!repos.length && connectors.some((c) => c.id === "github" && c.enabled),
  });
  const scroll = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<View | null>(null);
  const [review, setReview] = useState<ProjectPull | null>(null);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [limit, setLimit] = useState(8);
  const [merged, setMerged] = useState<Set<string>>(() => new Set());
  const pulls = projectPulls(open, context, repos, mine.data ?? []).filter((p) => !merged.has(p.key));
  const otherPulls = pulls.filter((p) => !p.needsYou);
  const work = open.map((item) => workState(item, activity.get(item.id), context.get(item.id) ?? [], seen));
  const active = work.filter((w) => w.working);
  const attentionRuns = runs.filter(runNeedsAttention);
  const running = runs.filter(runWorking);
  const reviews = pulls.filter((p) => p.needsYou);
  const reviewItems = new Set(reviews.map((p) => p.item?.id));
  const runItems = new Set(attentionRuns.map((r) => r.item_id));
  const issues = work.filter((w) => w.attention && (w.needsInput ||
    (!reviewItems.has(w.item.id) && !runItems.has(w.item.id))));
  const attention = issues.length + attentionRuns.length + reviews.length;
  const metrics = [
    { id: "attention", label: "Needs attention", count: attention, icon: "circle-dot", tone: "warning" },
    { id: "working", label: "In progress", count: active.length + running.length, icon: "activity", tone: "info" },
    { id: "pulls", label: "Pull requests", count: pulls.length, icon: "git-pull-request", tone: "accent" },
    { id: "work", label: "Open items", count: open.length, icon: "inbox", tone: "neutral" },
  ] as const;
  const select = (next: View | null) => {
    scroll.current?.scrollTo({ top: 0 });
    setView(next === view ? null : next);
    setLimit(8);
    setExpanded(null);
  };
  const taskRow = (entry: ReturnType<typeof workState>) => <WorkRow key={entry.item.id} entry={entry} onOpen={onThread} />;
  const pullRow = (pull: ProjectPull) => <PullRow key={pull.key} pull={pull} onOpen={setReview} />;
  const runRow = (run: ProjectRun) => (
    <ProjectRunRow key={run.id} run={run} open={expanded === run.id} toggle={() => setExpanded(expanded === run.id ? null : run.id)} onItem={onThread} onRun={onWorkflows} />
  );
  const rows = view === "work" ? work.map(taskRow)
    : view === "pulls" ? pulls.map(pullRow)
    : view === "working" ? [...active.map(taskRow), ...running.map(runRow)]
    : [...issues.map(taskRow), ...attentionRuns.map(runRow), ...reviews.map(pullRow)];
  const shown = view ? limit : 5;
  const succeeded = runs.filter((r) => r.status === "succeeded").length;
  const listed = new Set(issues);
  const recent = work.filter((w) => !listed.has(w) && !reviewItems.has(w.item.id));
  const summary = [...active, ...recent.filter((w) => !w.working)];
  const runSummary = Array.from(new Set([...attentionRuns, ...running, ...runs])).slice(0, 4);
  return (
    <div className="pjt-scroll" ref={scroll}>
      <div className="pj-dash">
        <header className="pj-heading">
          <div><h2>Overview</h2>{project.about && <p title={project.about}>{project.about}</p>}</div>
          <Button size="sm" icon="sparkles" onClick={onCoordinator}>Ask coordinator</Button>
        </header>
        <nav className="pj-metrics" aria-label="Project status">
          {metrics.map((m) => (
            <button key={m.id} aria-pressed={view === m.id} onClick={() => select(m.id)} className={cx("tone-" + m.tone)}>
              <span><Icon name={m.icon} size={15} />{m.label}</span>
              <strong>{m.count}</strong>
            </button>
          ))}
        </nav>
        {history.isError && <p role="alert" className="pj-dash-note">Workflow status unavailable. <button className="link-button" onClick={() => void history.refetch()}>Retry</button></p>}
        {mine.isError && <p className="pj-dash-note">Couldn’t refresh GitHub pull requests. Showing project links.</p>}
        <header className="pj-section-title">
          <h3>{view ? metrics.find((m) => m.id === view)?.label : "Needs attention"} <span>{rows.length}</span></h3>
          {view ? <button className="link-button" onClick={() => select(null)}>Back to overview</button>
            : rows.length > shown && <button className="link-button" onClick={() => select("attention")}>View all</button>}
        </header>
        <section className="pj-block" aria-label="Project activity">
          {rows.slice(0, shown)}
          {!rows.length && <p className="pj-dash-note">{history.isPending ? "Checking activity…" : view === "work" ? "No open work items." : view === "pulls" ? "No pull requests linked to this project." : view === "working" ? "No agents or workflows running." : "Nothing needs your attention right now."}</p>}
          {view && rows.length > limit && <button className="pj-more" onClick={() => setLimit(limit + 15)}>Show more</button>}
        </section>
        {!view && (
          <div className="pj-columns">
            <section>
              <header className="pj-section-title"><h3>Work items</h3><button className="link-button" onClick={onQueue}>Open queue</button></header>
              <div className="pj-block">
                {summary.slice(0, 5).map(taskRow)}
                {!summary.length && <p className="pj-dash-note">
                  {open.length ? "All open items need attention." : <><button className="link-button" onClick={onNewThread}>Start a thread</button> to add work to this project.</>}
                </p>}
              </div>
            </section>
            <section>
              <header className="pj-section-title"><h3>Workflows</h3><button className="link-button" onClick={() => onWorkflows()}>View all</button></header>
              <div className="pj-block">
                {runs.length ? (
                  <>
                    <div className="pj-run-summary">
                      <span><StatusDot tone="info" />{running.length} active</span>
                      <span><StatusDot tone="warning" />{attentionRuns.length} need attention</span>
                      <span><StatusDot tone="success" />{succeeded} succeeded</span>
                    </div>
                    {runSummary.map((r) => {
                      const look = runLabel(r);
                      return (
                        <button className="pj-run-link" key={r.id} title={r.item_title + " · " + timeAgo(r.started_at)} onClick={() => onWorkflows(r.id)}>
                          <Icon name="workflow" size={13} /><span>{r.workflow_name}</span>
                          <small className={"tone-" + look.tone}>{look.label}</small><Icon name="chevron-right" size={12} />
                        </button>
                      );
                    })}
                  </>
                ) : <p className="pj-dash-note">
                  {history.isPending ? "Checking runs…" : history.isError ? "Run history unavailable." : <>No runs yet. <button className="link-button" onClick={() => onWorkflows()}>Set up a workflow</button></>}
                </p>}
              </div>
            </section>
          </div>
        )}
        {!view && otherPulls.length > 0 && (
          <section>
            <header className="pj-section-title">
              <h3>{reviews.length ? "Other pull requests" : "Pull requests"}</h3>
              <button className="link-button" onClick={() => select("pulls")}>View all</button>
            </header>
            <div className="pj-block">{otherPulls.slice(0, 4).map(pullRow)}</div>
          </section>
        )}
      </div>
      {review && (
        <div className="rv-takeover">
          <Suspense fallback={<div className="pane-loading"><div className="skeleton" /></div>}>
            <Review repo={review.repo} number={review.number} sample={review.item?.source === "demo"} item={review.item}
              onBack={() => setReview(null)} onMerged={() => {
                setMerged((prev) => new Set(prev).add(review.key));
                void qc.invalidateQueries({ queryKey: ["github", "my-pulls"] });
                void qc.invalidateQueries({ queryKey: ["context-status"] });
              }} />
          </Suspense>
        </div>
      )}
    </div>
  );
}
