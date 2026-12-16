import { useLayoutEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Badge, Button, cx, EmptyState, StatusDot } from "../../design/components";
import { Icon } from "../../design/icons";
import { api } from "../../lib/api";
import { timeAgo } from "../../lib/format";
import { keys } from "../../lib/query";
import type { Project, ProjectRun, RunStatus, Status } from "../../lib/types";
import { RunDetail } from "../workflows/WorkflowsTab";
import { editProjectWorkflow, targetsProject } from "../workflows/projectLinks";
import { openRun } from "../workflows/runLinks";

export function useProjectRuns(id: string) {
  return useQuery({
    queryKey: keys.projectRuns(id), queryFn: () => api.projectWorkflowRuns(id),
    staleTime: 0, refetchInterval: 30_000,
  });
}

// Historical outcomes and current problems are different. A later success
// clears the problem without rewriting the failure in the history.
export const runNeedsAttention = (r: ProjectRun) =>
  r.state === "waiting_for_you" || r.state === "failed" || r.state === "held_back";
export const runWorking = (r: ProjectRun) => r.state === "running" || r.state === "waiting_on_agent";

const outcome: Record<RunStatus, Status> = {
  running: { label: "Running", tone: "info" },
  waiting: { label: "Agent working", tone: "info" },
  succeeded: { label: "Succeeded", tone: "success" },
  stopped: { label: "Stopped", tone: "neutral" },
  failed: { label: "Failed", tone: "danger" },
  blocked: { label: "Blocked", tone: "warning" },
  throttled: { label: "Held back", tone: "warning" },
  loop_stopped: { label: "Loop stopped", tone: "neutral" },
};

export function runLabel(r: ProjectRun): Status {
  if (r.state === "waiting_for_you") return { label: r.status === "blocked" ? "Needs approval" : "Needs answer", tone: "warning" };
  if (r.declined) return { label: "Declined", tone: "neutral" };
  return outcome[r.status];
}

export function ProjectRunRow({ run, open, toggle, onItem, onRun }: {
  run: ProjectRun; open: boolean; toggle: () => void; onItem: (id: string) => void; onRun: (id: string) => void;
}) {
  const look = runLabel(run);

  return (
    <div className={cx("pj-run", open && "expanded")}>
      <button className="pj-line" onClick={toggle} aria-expanded={open}>
        <span className={cx("pj-symbol", "tone-" + look.tone)}><Icon name="workflow" size={15} /></span>
        <span className="pj-copy">
          <strong>{run.workflow_name}</strong>
          <small title={run.item_title}>{run.item_title}</small>
        </span>
        <Badge tone={look.tone}>{look.label}</Badge>
        <time title={new Date(run.started_at).toLocaleString()}>{timeAgo(run.started_at)}</time>
        <Icon name={open ? "chevron-down" : "chevron-right"} size={13} />
      </button>
      {open && <ExpandedRun id={run.id} onRun={onRun} onItem={onItem} />}
    </div>
  );
}

function ExpandedRun({ id, onRun, onItem }: { id: string; onRun: (id: string) => void; onItem: (id: string) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const detail = useQuery({
    queryKey: ["workflow-run-view", id], queryFn: () => api.workflowRunView(id), staleTime: 0,
  });
  useLayoutEffect(() => {
    if (detail.isPending) return;
    const row = ref.current?.parentElement;
    const scroll = row?.closest(".pjt-scroll");
    if (row && scroll) row.scrollIntoView({ block: row.clientHeight > scroll.clientHeight ? "start" : "nearest" });
  }, [id, detail.isPending]);
  return (
    <div ref={ref}>
      {detail.data ? (
        <RunDetail run={detail.data.run} onOpen={onRun} onItem={onItem} />
      ) : detail.isPending ? <div className="skeleton" /> : <p className="pj-dash-note">Run details unavailable. <button className="link-button" onClick={() => void detail.refetch()}>Retry</button></p>}
    </div>
  );
}

type Filter = "all" | "attention" | "working" | "success";
const filters: { id: Filter; label: string; test: (r: ProjectRun) => boolean }[] = [
  { id: "all", label: "All runs", test: () => true },
  { id: "attention", label: "Needs attention", test: runNeedsAttention },
  { id: "working", label: "In progress", test: runWorking },
  { id: "success", label: "Succeeded", test: (r) => r.status === "succeeded" },
];

export function ProjectWorkflows({ project, initialRun, onItem }: {
  project: Project; initialRun: string | null; onItem: (id: string) => void;
}) {
  const history = useProjectRuns(project.id);
  const definitions = useQuery({ queryKey: ["workflows"], queryFn: api.workflowsList, staleTime: 0 });
  const [filter, setFilter] = useState<Filter>("all");
  const [workflow, setWorkflow] = useState("");
  const [expanded, setExpanded] = useState(initialRun);
  const [limit, setLimit] = useState(15);
  const runs = history.data ?? [];
  const workflows = (definitions.data ?? []).filter((w) => targetsProject(w, project.id) || runs.some((r) => r.workflow_id === w.id));
  const selected = workflows.find((w) => w.id === workflow);
  const scoped = selected ? runs.filter((r) => r.workflow_id === selected.id) : runs;
  const shown = scoped.filter(filters.find((f) => f.id === filter)!.test);
  const visible = Math.max(limit, shown.findIndex((r) => r.id === expanded) + 1);
  const show = (id: string) => {
    if (!runs.some((r) => r.id === id)) return openRun(id);
    setWorkflow("");
    setFilter("all");
    setLimit(runs.length);
    setExpanded(id);
  };
  const create = () => editProjectWorkflow(project);
  return (
    <div className="pjt-scroll">
      <div className="pj-dash pj-flows">
        <header className="pj-heading">
          <div><h2>Workflows</h2><p>Automations for {project.name} and shared workflows that ran on its items.</p></div>
          <Button size="sm" icon="plus" onClick={create}>New workflow</Button>
        </header>
        {(history.isError || definitions.isError) && <p role="alert" className="pj-dash-note">Some workflows couldn’t load. <button className="link-button" onClick={() => { void history.refetch(); void definitions.refetch(); }}>Retry</button></p>}
        {history.isPending || definitions.isPending ? <div className="skeleton" /> : !workflows.length && !runs.length ? (
          !history.isError && !definitions.isError && <EmptyState icon="workflow" title="No project workflows yet">Create a workflow with a trigger for {project.name}. Its runs and any requests for approval will appear here.</EmptyState>
        ) : (
          <>
            {!!workflows.length && <section className="pj-block" aria-label="Workflow definitions">
              {workflows.map((w) => {
                const own = targetsProject(w, project.id);
                const recent = runs.filter((r) => r.workflow_id === w.id);
                const issues = recent.filter(runNeedsAttention).length;
                const running = recent.filter(runWorking).length;
                return (
                  <div key={w.id} className="pj-workflow">
                    <button className="pj-line" aria-pressed={workflow === w.id} onClick={() => {
                      setWorkflow(workflow === w.id ? "" : w.id); setLimit(15); setFilter("all"); setExpanded(null);
                    }}>
                      <StatusDot tone={w.enabled ? "success" : "neutral"} />
                      <span className="pj-copy">
                        <strong>{w.name}</strong>
                        <small>{own ? project.name : "Shared"} · {w.enabled ? "On" : "Off"} · {recent.length ? "Last run " + timeAgo(recent[0].started_at) : "No runs yet"}</small>
                      </span>
                      {!!issues && <Badge tone="warning">{issues} need attention</Badge>}
                      {!!running && <Badge tone="info">{running} active</Badge>}
                      <span className="subtle">{recent.length} {recent.length === 1 ? "run" : "runs"}</span>
                    </button>
                    <button className="icon-btn" title={own ? "Edit workflow" : "Edit shared workflow"} aria-label={`Edit ${w.name}`} onClick={() => editProjectWorkflow(project, w)}><Icon name="edit" size={14} /></button>
                  </div>
                );
              })}
            </section>}
            <header className="pj-section-title">
              <h3>{selected ? selected.name : "Run history"}</h3>
              {selected ? <button className="link-button" onClick={() => setWorkflow("")}>Show all workflows</button> : <small>Latest 100 runs and outstanding issues</small>}
            </header>
            <nav className="pj-filters" aria-label="Filter runs">
              {filters.map((f) => <button key={f.id} aria-pressed={filter === f.id} onClick={() => { setFilter(f.id); setLimit(15); setExpanded(null); }}>{f.label} <span>{scoped.filter(f.test).length}</span></button>)}
            </nav>
            <section className="pj-block" aria-label="Project runs">
              {shown.slice(0, visible).map((r) => <ProjectRunRow key={r.id} run={r} open={expanded === r.id} toggle={() => setExpanded(expanded === r.id ? null : r.id)} onItem={onItem} onRun={show} />)}
              {!shown.length && <p className="pj-dash-note">No matching runs.</p>}
              {shown.length > visible && <button className="pj-more" onClick={() => setLimit(visible + 20)}>Show more runs</button>}
            </section>
          </>
        )}
      </div>
    </div>
  );
}
