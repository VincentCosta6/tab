import test from "node:test";
import assert from "node:assert/strict";
import { chatPulls, pullTimeline } from "../src/modules/work/chatResults.ts";
import { isMergedPull, parsePullUrl, uniquePulls } from "../src/modules/github/pullRefs.ts";

const base = "https://github.com/Acme/repo/pull/";
const reply = content => ({ content, role: "assistant", kind: "text" });

test("pull identity deduplicates chat, file, context and watch links safely", () => {
  const pulls = uniquePulls([base + "42/files#diff-3", base.toLowerCase() + "42", base + "42?tab=a", "https://www.github.com/foo/bar/pull/42", null]);
  assert.deepEqual(pulls, [
    { repo: "Acme/repo", number: 42, url: base + "42" },
    { repo: "foo/bar", number: 42, url: "https://github.com/foo/bar/pull/42" },
  ]);
  for (const bad of ["https://evilgithub.com/x/y/pull/3", "https://github.com/../x/pull/1", "https://user:pass@github.com/a/b/pull/2", base + "2evil", base + "0", base + "99999999999999999"]) assert.equal(parsePullUrl(bad), null);
});

test("PR list includes old turns, user links, actual PR creation and watch cards only", () => {
  const tool = (id, command) => ({ id, kind: "tool", meta: { input: { command } } });
  const msgs = [
    { ...reply(base + "1"), role: "user" },
    reply("| [Merged](" + base + "11/files) | " + base + "12|"),
    reply("Inspect [the diff](" + base + "2/files)"),
    reply("```html\n" + base + "3\n```"),
    { ...reply(base + "4"), kind: "thinking" },
    tool(5, "gh pr create --fill"), tool(6, "cat output"), tool(7, "gh pr create"),
    { kind: "tool", id: 8, meta: { tool: "mcp__github__create_pull_request" } },
    { ...reply(base + "9"), role: "user", meta: { autofix: { url: base + "10" } } },
  ];
  const results = new Map([5, 6, 7, 8].map(id => [id, { content: base + id, meta: { is_error: id === 7 } }]));
  assert.deepEqual(uniquePulls(chatPulls(msgs, results).urls).map(p => p.number), [10, 8, 5, 2, 12, 11, 1]);
});

test("chat events distinguish the creation result, a mention and a later Autofix handoff", () => {
  const at = minutes => new Date(minutes * 60_000).toISOString();
  const tool = { id: 1, kind: "tool", meta: { tool: "create_pull_request" }, created_at: at(1) };
  const messages = [
    tool,
    { ...reply(base + "1/files and " + base + "2"), id: 3, created_at: at(3) },
    { ...reply(base + "2#comment"), id: 4, created_at: at(4) },
    { role: "user", id: 5, meta: { autofix: { url: base + "1" } }, created_at: at(5) },
  ];
  const { events } = chatPulls(messages, new Map([[1, { content: base + "1", created_at: at(2) }]]));
  assert.deepEqual(events.map(e => [e.action, e.pull.number, e.message, e.at]), [
    ["created", 1, 1, at(2)], ["mentioned", 2, 3, at(3)], ["autofix", 1, 5, at(5)],
  ]);
  const history = [
    { id: 1, kind: "session_started", at: at(0) },
    { id: 2, kind: "linked", at: at(1), detail: { ref_item_id: "task" } },
    { id: 3, kind: "linked", at: at(4), detail: { url: base + "1" } },
  ];
  const rows = pullTimeline(history, events, new Map([["task", base + "2/files"]]));
  assert.deepEqual(rows.map(row => row.event?.action ?? row.activity.kind), ["session_started", "linked", "created", "autofix"]);
  assert.equal(rows[1].event.message, 3);
  assert.equal(rows[1].at, at(1));
});

test("only merged PRs leave the default item list when their state arrives", () => {
  assert.equal(isMergedPull(), false);
  assert.equal(isMergedPull({ pull: { state: "open" } }), false);
  assert.equal(isMergedPull({ pull: { state: "closed" } }), false);
  assert.equal(isMergedPull({ pull: { state: "merged" } }), true);
  assert.equal(isMergedPull({ status: { tone: "merged" } }), true);
  assert.equal(isMergedPull({ pull: { state: "open" } }, { tone: "merged" }), true);
});
