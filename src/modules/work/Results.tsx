import { useRef, useState, type ReactNode } from "react";
import { HtmlFrame } from "../../design/FileStage";
import { Icon } from "../../design/icons";
import { BareLink } from "../../design/markdown";
import { openItem } from "../../lib/links";
import { parsePullUrl } from "../github/pullRefs";
import type { ChatResult } from "./chatResults";
import "./results.css";

type View = "results" | "transcript";

export function ViewPicker({ view, onChange }: { view: View; onChange: (v: View) => void }) {
  return (
    <div className="view-picker" role="group" aria-label="Chat view">
      <button aria-pressed={view === "results"} onClick={() => onChange("results")}>Results</button>
      <button aria-pressed={view === "transcript"} onClick={() => onChange("transcript")}>Transcript</button>
    </div>
  );
}

function HtmlResult({ html }: { html: string }) {
  const [open, setOpen] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  return <div className="result-html">
    <button aria-haspopup="dialog" onClick={() => { setOpen(true); dialog.current?.showModal(); }}>
      <Icon name="globe" size={15} /> Preview HTML <Icon name="maximize" size={13} />
    </button>
    <dialog ref={dialog} aria-label="HTML preview" onClose={() => setOpen(false)}
      onKeyDown={e => e.stopPropagation()}>
      <header><span>HTML preview</span>
        <button aria-label="Close HTML preview" onClick={() => dialog.current?.close()}><Icon name="x" size={15} /></button>
      </header>
      {open && <HtmlFrame html={html} title="HTML preview" />}
    </dialog>
  </div>;
}

function Points({ kind, lines, reveal }: { reveal?: boolean; kind: "questions" | "decisions" | "blockers"; lines: string[] }) {
  const [all, setAll] = useState(false);
  if (!lines.length) return null;
  const max = reveal ? lines.length : kind === "questions" ? 3 : 2;
  const labels = { questions: "Question", decisions: "Decision", blockers: "Needs attention" };
  return (
    <div className={`result-points ${kind}`}>
      <strong><Icon name={kind === "questions" ? "message" : kind === "decisions" ? "check" : "alert"} size={13} />
        {labels[kind]}{lines.length > 1 && kind !== "blockers" ? "s" : ""}
      </strong>
      {(all ? lines : lines.slice(0, max)).map(line => <div key={line}>{line}</div>)}
      {lines.length > max && <button onClick={() => setAll(!all)}>{all ? "Show less" : `Show ${lines.length - max} more`}</button>}
    </div>
  );
}

export function Results({ data, files, details, running, turnId, reveal }: {
  turnId: number; reveal?: string;
  data: ChatResult; files?: ReactNode; details: ReactNode; running: boolean;
}) {
  const [expanded, setExpanded] = useState(false);
  const [all, setAll] = useState(false);
  // PRs from every turn share one live list above the composer.
  const links = data.links.filter(url => !parsePullUrl(url));
  const hasOutput = !!files || !!data.html.length || !!data.links.length || !!data.threads.length;
  const focused = !!data.questions.length || !!data.decisions.length || !!data.blockers.length;
  const toggle = <button className="result-disclosure" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
    <Icon name={expanded ? "chevron-down" : "chevron-right"} size={12} />
    {expanded ? "Hide details" : running ? "View activity" : "Full reply"}
    {data.failed > 0 && <span>{data.failed} failed tool {data.failed === 1 ? "call" : "calls"}</span>}
  </button>;
  if (expanded) return <>{toggle}{details}{files}</>;
  return <div className="result-turn" data-result={turnId}>
    {files}
    {data.html.map((html, i) => <HtmlResult key={i} html={html} />)}
    {links.length > 0 && <div className="result-links markdown">
      {(all ? links : links.slice(0, 4)).map(href => <BareLink href={href} key={href} />)}
      {links.length > 4 && <button onClick={() => setAll(!all)}>{all ? "Show less" : `+${links.length - 4} links`}</button>}
    </div>}
    {data.threads.map(t => <button className="result-thread" key={t.item} onClick={() => openItem(t.item)}>
      <Icon name="message" size={14} /> {t.title} <small>{t.started ? "Started" : "Registered"}</small><Icon name="chevron-right" size={13} />
    </button>)}
    {!hasOutput && !focused && data.summary && <div className="result-summary">{data.summary}</div>}
    <Points kind="blockers" reveal={reveal === "blockers"} lines={data.blockers} />
    <Points kind="decisions" reveal={reveal === "decisions"} lines={data.decisions} />
    <Points kind="questions" reveal={reveal === "questions"} lines={data.questions} />
    {toggle}
  </div>;
}
