import { showTab } from "../../lib/nav";
import type { Project, Workflow } from "../../lib/types";

// Workflow definitions are shared. A project-specific item trigger uses the
// same condition as the workflow engine, so it travels with the workflow.
export function targetsProject(w: Workflow, projectId: string) {
  return w.trigger.type === "item" && w.trigger.when.some((c) =>
    c.field === "item.project_id" && c.op === "equals" && c.value === projectId);
}

type Request = { project: Project; workflow?: Workflow };
let request: Request | null = null;

export function editProjectWorkflow(project: Project, workflow?: Workflow) {
  request = { project, workflow };
  showTab("workflows");
}

// Read during render, consume on mount. React can repeat the initial render.
export const pendingProjectWorkflow = () => request;
export function clearProjectWorkflow(opened: Request | null) {
  if (request === opened) request = null;
}
