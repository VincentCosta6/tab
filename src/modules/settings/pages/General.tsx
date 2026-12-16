import { Card, FormRow, Section, Toggle } from "../../../design/components";
import { Icon } from "../../../design/icons";
import { useDraft } from "../draft";

export function GeneralPage() {
  const { draft: { agent }, set } = useDraft();
  const view = agent.chat_view ?? "results";
  return <>
    <Section title="Default chat view">
      <Card>
        <div className="chat-view-options" role="group" aria-label="Default chat view">
          {(["results", "transcript"] as const).map((mode) => (
            <button key={mode} aria-pressed={mode === view} onClick={() => set(c => { c.agent.chat_view = mode; })}>
              <div aria-hidden className={`chat-sample sample-${mode}`}>
                <div className="sample-prompt" />
                {mode === "results"
                  ? <><div className="sample-artifact"><Icon name="image" size={21} /></div>
                      <div className="sample-link"><Icon name="git-pull-request" size={12} /><i /></div></>
                  : <><i /><i /><i /><div className="sample-tool"><Icon name="terminal" size={12} /><i /></div><i /><i /></>}
              </div>
              <span>{mode === "results" ? "Results" : "Transcript"}</span>
              <small>{mode === "results" ? "Files, links, decisions and questions" : "Full replies and tool activity"}</small>
            </button>
          ))}
        </div>
        <FormRow label="Brief replies" help="Ask every model to lead with the result and skip narration.">
          <Toggle label="Brief replies" checked={agent.brief_replies !== false} onChange={v => set(c => { c.agent.brief_replies = v; })} />
        </FormRow>
      </Card>
    </Section>
    <Section title="Pull requests">
      <Card>
        <FormRow label="Autofix new PRs in context" help="Watch for comments, failed checks and merge conflicts on this device. The task’s agent can push fixes and reply to reviewers. Changing this default leaves existing watches alone.">
          <Toggle label="Autofix new PRs in context" checked={!!agent.autofix} onChange={v => set(c => { c.agent.autofix = v; })} />
        </FormRow>
      </Card>
    </Section>
    <Section title="Suggestions">
      <Card>
        <FormRow label="Suggested replies" help="Press Tab to fill in a suggested reply.">
          <Toggle label="Suggested replies" checked={agent.suggest_replies !== false} onChange={v => set(c => { c.agent.suggest_replies = v; })} />
        </FormRow>
        <FormRow label="Workflow ideas" help="Look for repeatable tasks when you finish a chat.">
          <Toggle label="Workflow ideas" checked={agent.workflow_ideas !== false} onChange={v => set(c => { c.agent.workflow_ideas = v; })} />
        </FormRow>
      </Card>
    </Section>
  </>;
}
