// A read-only projection of the existing transcript. Only take text from
// assistant messages. In particular, never promote questions or links found
// in arbitrary tool output to things the agent is asking the person to do.
import type { Activity, SessionMessage } from "../../lib/types";
import { parsePullUrl, type PullRef } from "../github/pullRefs.ts";

type Kind = "questions" | "decisions" | "blockers";
export interface ChatResult {
  summary: string;
  questions: string[];
  decisions: string[];
  blockers: string[];
  links: string[];
  html: string[];
  threads: { item: string; title: string; started: boolean }[];
  failed: number;
}

function labelOf(label: string): Kind {
  if (/question|needs? (you|input)/i.test(label)) return "questions";
  if (/decision|chose|decided|opted/i.test(label)) return "decisions";
  return "blockers";
}

const heading = /^(decisions?|questions?(?: for you)?|needs? (?:you|input)|blockers?|blocked|warnings?|caveats?|risks?)\s*(?::\s*|[—–]\s*|$)/i;

const web = /https?:\/\/[^\s<>"'`\])]+/gi;

function parseText(text: string, out: ChatResult, show: boolean, presented: boolean) {
  let section: Kind | undefined;
  let fence: string | undefined;
  let html: string[] | undefined;
  let lead = "";
  let fallback = "";
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (fence) {
      if (line.startsWith(fence)) {
        if (html?.length && show) out.html.push(html.join("\n"));
        html = undefined;
        fence = undefined;
      } else html?.push(raw);
      continue;
    }
    const open = /^(`{3,}|~{3,})\s*(\w*)/.exec(line);
    if (open) {
      fence = open[1];
      if (/^html?$/i.test(open[2])) html = [];
      continue;
    }
    if (!line || line.startsWith(">")) continue;
    // Tables often contain a whole list of PRs. Keep their links, but don't
    // turn a table row into a summary, decision or question.
    if (line.startsWith("|")) {
      for (const cell of line.split("|")) {
        for (const value of cell.match(web) ?? []) {
          const pull = parsePullUrl(value.replace(/[.,:;!?]+$/, ""));
          if (pull) out.links.push(pull.url);
        }
      }
      continue;
    }
    const plain = line.replace(/!?\[([^\]]*)\]\(([^)]+)\)/g, (_, title, href) =>
      /^https?:/i.test(href) ? title + " " + href : "")
      .replace(web, value => {
        const href = value.replace(/[.,:;!?]+$/, "");
        try {
          const url = new URL(href);
          if (!url.username && !url.password && (show || parsePullUrl(href))) out.links.push(href);
        } catch { /* unfinished link */ }
        return value.endsWith("?") && !href.includes("?") ? "?" : "";
      })
      .replace(/^`[^`]+\.[a-z0-9]{1,8}`$/i, "")
      .replace(/^(?:#{1,6}\s*|[-*•]\s+|\d+[.)]\s+)/, "")
      .replace(/\*\*|__|`/g, "").trim();
    if (!plain) continue;
    const label = heading.exec(plain);
    if (label) {
      const rest = plain.slice(label[0].length).trim();
      section = rest ? undefined : labelOf(label[1]);
      if (rest && show) out[labelOf(label[1])].push(rest);
      continue;
    }
    if (/^#/.test(line)) { section = undefined; continue; }
    if (section && /^(?:[-*•]|\d+[.)])\s/.test(line) && show) {
      out[section].push(plain);
      continue;
    }
    if (!show) continue;
    if (section) {
      out[section].push(plain);
      section = undefined;
      continue;
    }
    section = undefined;
    for (const sentence of plain.split(/(?<=[.!?])\s+(?=[A-Z0-9])/)) {
      fallback ||= sentence;
      if (/[?？]$/.test(sentence)) out.questions.push(sentence);
      else if (/^(?:we|i) (?:decided|chose|opted)\b/i.test(sentence)) out.decisions.push(sentence);
      else if (/\b(?:blocked by|blocked on|couldn['’]t|unable to|failed to|tests? failed|not verified|didn['’]t run)\b/i.test(sentence)) out.blockers.push(sentence);
      else if (!lead && !/^(?:i['’]ll |let me |here['’]s |i looked |i['’]m |yes\.?$|done[.!]?$)/i.test(sentence)
        && !/[:—]$/.test(sentence) && sentence.length > 2) lead = sentence;
    }
  }
  const summary = lead || fallback;
  if (summary && (presented || !out.summary)) {
    out.summary = summary.length > 180 ? summary.slice(0, 177).replace(/\s+\S*$/, "") + "…" : summary;
  }
}

function emptyResult(): ChatResult {
  return { summary: "", questions: [], decisions: [], blockers: [], links: [], html: [], threads: [], failed: 0 };
}

function createdPull(m: SessionMessage, result?: SessionMessage) {
  if (!result || result.meta?.is_error) return;
  if (/\bgh\s+pr\s+create\b/.test(m.meta?.input?.command) || /create_pull_request$/.test(m.meta?.tool)) {
    return result.content.match(/https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/[1-9]\d*(?=$|[\s"'#?/)\]}])/i)?.[0];
  }
}

export interface PullEvent {
  pull: PullRef;
  action: "created" | "mentioned" | "autofix" | "linked";
  message?: number;
  at: string;
  by?: string | null;
}
export type ChatPulls = { urls: string[]; events: PullEvent[] };

// Keep the first mention at its original position, even across paginated
// turns. Only a successful creation tool proves a PR was opened here.
export function chatPulls(messages: SessionMessage[], results: Map<number, SessionMessage>): ChatPulls {
  const urls: string[] = [];
  const events: PullEvent[] = [];
  const seen = new Set<string>();
  for (const m of messages) {
    const record = (url: string, action: PullEvent["action"], at = m.created_at) => {
      const pull = parsePullUrl(url);
      if (!pull) return;
      urls.push(pull.url);
      const key = pull.url.toLowerCase();
      if (seen.has(key) && action !== "autofix") return;
      seen.add(key);
      events.push({ pull, action, message: m.id, at, by: action === "autofix" ? null : m.role === "user" ? "you" : "agent" });
    };
    if (m.role === "user" && m.meta?.autofix) record(m.meta.autofix.url, "autofix");
    else if (m.kind === "text" && (m.role === "assistant" || m.role === "user") && /github\.com\//i.test(m.content)) {
      const out = emptyResult();
      parseText(m.content, out, false, false);
      for (const url of out.links) record(url, "mentioned");
    } else if (m.kind === "tool") {
      const result = results.get(m.id);
      const url = createdPull(m, result);
      if (url) record(url, "created", result?.created_at);
    }
  }
  return { urls: urls.reverse(), events };
}

// Timeline's existing context entries may refer to the very same PR. Keep
// the original activity timestamp and the jump to its chat message.
export function pullTimeline(activity: Activity[], events: PullEvent[], refs: Map<string, string> = new Map()) {
  type Row = { at: string; activity: Activity } | { at: string; event: PullEvent };
  const rows: Row[] = events.map(event => ({ at: event.at, event }));
  const byPull = new Map(events.filter(e => e.action !== "autofix").map(e => [e.pull.url.toLowerCase(), e]));
  for (const a of activity) {
    const url = typeof a.detail?.url === "string" ? a.detail.url : refs.get(String(a.detail?.ref_item_id));
    const pull = a.kind === "linked" ? parsePullUrl(url) : null;
    if (!pull) {
      rows.push({ at: a.at, activity: a });
      continue;
    }
    const key = pull.url.toLowerCase();
    const prior = byPull.get(key);
    if (prior?.action === "mentioned" && Date.parse(a.at) <= Date.parse(prior.at)) {
      const index = rows.findIndex(row => "event" in row && row.event === prior);
      rows.splice(index, 1);
    } else if (prior) continue;
    const event: PullEvent = { at: a.at, pull, action: "linked", by: a.by, message: prior?.message };
    rows.push({ at: a.at, event });
    byPull.set(key, event);
  }
  return rows.sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
}

export function chatResult(messages: SessionMessage[], results: Map<number, SessionMessage>, folded: Set<number>): ChatResult {
  const out = emptyResult();
  for (const m of messages) {
    if (m.role === "assistant" && m.kind === "text") {
      const presented = m.meta?.presented === true;
      parseText(m.content, out, presented || !folded.has(m.id), presented);
    }
    if (m.kind !== "tool") continue;
    const result = results.get(m.id);
    if (!result) continue;
    if (result.meta?.is_error) { out.failed++; continue; }
    if (/(^|_)tab_register_thread$/.test(m.meta?.tool)) {
      try {
        const r = JSON.parse(result.content);
        if (typeof r.item_id === "string" && typeof r.title === "string") {
          out.threads.push({ item: r.item_id, title: r.title, started: r.started === true });
          if (typeof r.start_error === "string") out.blockers.push(r.start_error);
        }
      } catch { /* Some adapters return only a display label. */ }
    }
    const url = createdPull(m, result);
    if (url) out.links.push(url);
  }
  for (const key of ["questions", "decisions", "blockers", "links", "html"] as const) out[key] = [...new Set(out[key])];
  out.links.sort((a, b) => Number(!!parsePullUrl(b)) - Number(!!parsePullUrl(a)));
  return out;
}

/** Context navigation only indexes the same visible outputs as Results. */
export type ChatJump = { message: number; kind: Kind | "html" | "pull"; text: string };
export function chatHighlights(messages: SessionMessage[], folded: Set<number>) {
  const jumps: ChatJump[] = [];
  const links = new Set<string>();
  for (const m of [...messages].reverse()) {
    if (m.role !== "assistant" || m.kind !== "text" || (folded.has(m.id) && !m.meta?.presented)) continue;
    const result = chatResult([m], new Map(), folded);
    for (const kind of ["questions", "blockers", "decisions"] as const) {
      for (const text of result[kind]) jumps.push({ message: m.id, kind, text });
    }
    if (result.html.length) {
      const title = /<title[^>]*>([^<]+)<\/title>/i.exec(result.html[0])?.[1];
      jumps.push({ message: m.id, kind: "html", text: title || "HTML preview" });
    }
    for (const url of result.links) links.add(url);
  }
  return { jumps, links: [...links] };
}
