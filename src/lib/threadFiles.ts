// The files in a chat: what the person attached and what the agent named
// (screenshots, reports, a file it wrote). The file stage steps through
// them, the context rail lists them and the tray above the composer pins
// them, so a file doesn't mean scrolling back up the chat to find it.

import { useMemo } from "react";
import { fileName, isFilePath, isImagePath, isLocalPath, resolvePath } from "./images";
import type { Chat, SessionMessage } from "./types";

export interface ThreadFile {
  path: string;
  name: string;
  /** Who brought it into the chat. */
  from: "you" | "agent";
  /** An attachment the agent replaced with its own version: the file it was. */
  original?: string;
}

export function pairTools(messages: SessionMessage[]) {
  const results = new Map<number, SessionMessage>();
  // Pair each tool call with its result: by id when the agent ran several at once, else the one that follows it.
  const byUseId = new Map<string, SessionMessage>();
  messages.forEach((m) => m.kind === "tool_result" && m.meta?.tool_use_id && byUseId.set(m.meta.tool_use_id, m));
  messages.forEach((m, i) => {
    if (m.kind !== "tool") return;
    const r = (m.meta?.id && byUseId.get(m.meta.id)) || (messages[i + 1]?.kind === "tool_result" && !messages[i + 1].meta?.tool_use_id ? messages[i + 1] : undefined);
    if (r) results.set(m.id, r);
  });
  return results;
}

const WRITE_TOOLS = new Set(["Write", "write", "Edit", "edit", "MultiEdit", "NotebookEdit", "apply_patch"]);
const toolName = (t: string) => t.replace(/^mcp__[^_]+(?:_[^_]+)*?__/, "").split(":")[0];

/** A direct file write, excluding arbitrary shell arguments and reads. */
function writtenFile(m: SessionMessage, base: string | null): string | null {
  if (m.kind !== "tool" || !WRITE_TOOLS.has(toolName(m.meta?.tool ?? ""))) return null;
  const input = m.meta?.input ?? {};
  const raw = input.file_path ?? input.filePath ?? input.notebook_path ?? input.path;
  if (typeof raw !== "string") return null;
  const path = resolvePath(raw, base);
  return isLocalPath(path) ? path : null;
}

/** Surface visual deliverables from direct writes. Routine edits to project
 * documentation stay in the transcript unless the reply names them. */
export function writtenOutput(m: SessionMessage, base: string | null): string | null {
  const path = writtenFile(m, base);
  return path && isShowable(path) && !/\.(mdx?|markdown)$/i.test(path) ? path : null;
}

/** Local files an agent's reply names, in the order it names them, as its markdown shows them. */
export function filesInText(text: string, base: string | null): string[] {
  const out: string[] = [];
  const blocks = text.replace(/\r\n/g, "\n").split(/\n{2,}/).filter((b) => !b.startsWith("```"));
  const re = /!\[[^\]]*\]\(([^)\s]+)\)|`([^`]+)`|\[[^\]]+\]\(([^)\s]+)\)/g;
  for (const b of blocks) {
    let m: RegExpExecArray | null;
    while ((m = re.exec(b))) {
      const [, img, code, href] = m;
      if (img) {
        const p = resolvePath(img, base);
        if (isLocalPath(p)) out.push(p);
      } else if (code) {
        const t = code.trim();
        if (isShowable(t) && (/[\\/]/.test(t) || isImagePath(t) || /\.html?$/i.test(t)) && !/\s/.test(t) && !/^[a-z]+:\/\//i.test(t)) {
          const p = resolvePath(t, base);
          if (isLocalPath(p)) out.push(p);
        } else if (isLocalPath(t) && isFilePath(t)) out.push(t);
      } else if (href && !/^https?:/.test(href)) {
        const p = resolvePath(href.replace(/^file:\/\//, ""), base);
        if (isLocalPath(p) && isFilePath(p)) out.push(p);
      }
    }
  }
  return out;
}

/**
 * The chat's files, oldest first, each once. When the agent writes a file
 * with the same name as one the person attached, its version takes the
 * attachment's place (keeping `original`), so the file on show follows it.
 */
export function threadFiles(messages: SessionMessage[], base: string | null): ThreadFile[] {
  const results = pairTools(messages);
  const list: ThreadFile[] = [];
  const byPath = new Map<string, ThreadFile>();
  const attached = new Map<string, ThreadFile>(); // by lowercased name
  const add = (path: string, from: ThreadFile["from"]) => {
    if (byPath.has(path)) return;
    const name = fileName(path);
    const earlier = from === "agent" ? attached.get(name.toLowerCase()) : undefined;
    if (earlier) {
      // The agent's version of an attachment: it stands in for it.
      earlier.original ??= earlier.path;
      earlier.path = path;
      byPath.set(path, earlier);
      return;
    }
    const f: ThreadFile = { path, name, from };
    list.push(f);
    byPath.set(path, f);
    if (from === "you") attached.set(name.toLowerCase(), f);
  };
  for (const m of messages) {
    if (m.role === "user") {
      const paths: unknown = m.meta?.attachments;
      if (Array.isArray(paths)) for (const p of paths) if (typeof p === "string") add(p, "you");
    } else if (m.kind === "text" && m.role === "assistant") {
      for (const p of filesInText(m.content, base)) add(p, "agent");
    } else if (m.kind === "tool") {
      const result = results.get(m.id);
      if (!result || result.meta?.is_error) continue;
      const p = writtenFile(m, base);
      if (p && (attached.has(fileName(p).toLowerCase()) || writtenOutput(m, base))) add(p, "agent");
    }
  }
  return list;
}

/** Files made to be looked at (images, PDFs, markdown docs, pages), not source code. */
export function isShowable(path: string): boolean {
  if (isImagePath(path)) return true;
  const ext = /\.([A-Za-z0-9]+)$/.exec(path.split(/[?#]/)[0])?.[1].toLowerCase() ?? "";
  return ["pdf", "md", "markdown", "mdx", "html", "htm", "svg", "mp4", "mov", "webm"].includes(ext);
}

/**
 * What the chat pins beside itself: what the agent made for the person to
 * look at. Their own attachments still travel with the chat (another agent
 * picking it up elsewhere needs them) but they already know those.
 */
export const isPinned = (f: ThreadFile) => (f.from === "agent" || !!f.original) && isShowable(f.path);

export function useThreadFiles(chat: Chat | undefined): ThreadFile[] {
  const messages = chat?.messages;
  const base = chat?.session?.cwd ?? null;
  return useMemo(() => threadFiles(messages ?? [], base), [messages, base]);
}
