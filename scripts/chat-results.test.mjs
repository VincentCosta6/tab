// node --experimental-strip-types --test scripts/chat-results.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { chatResult, chatHighlights } from "../src/modules/work/chatResults.ts";

const reply = (content, id = 1, meta = {}) => ({ role: "assistant", kind: "text", content, id, meta });
const project = (messages, results = [], folded = []) => chatResult(messages, new Map(results), new Set(folded));

test("a short answer survives, narration and code stay in the transcript", () => {
  assert.equal(project([reply("42")]).summary, "42");
  assert.equal(project([reply("I’ll investigate. Found the missing index. More explanation.")]).summary, "Found the missing index.");
  assert.ok(project([reply("Text ".repeat(300))]).summary.length <= 180);
  assert.equal(project([reply("Checking the build…")], [], [1]).summary, "");
  assert.deepEqual(project([reply("```ts\nconst x = 'Ship it?';\n```")]).questions, []);
});

test("decisions, questions and failures are distinct from links and HTML", () => {
  const data = project([reply([
    "Here's the long explanation.",
    "## Decisions", "- Ship behind a flag.", "- Keep the old URL.",
    "**Question:** Should we roll out today?",
    "I couldn't verify signing.",
    "[Preview](https://demo.test/try) and https://github.com/owner/repo/pull/21.",
    "https://github.com/owner/repo/pull/21",
    "```html", "<h1>Preview?</h1>", "<p>https://ignored.test/</p>", "```",
  ].join("\n"))]);
  assert.deepEqual(data.decisions, ["Ship behind a flag.", "Keep the old URL."]);
  assert.deepEqual(data.questions, ["Should we roll out today?"]);
  assert.deepEqual(data.blockers, ["I couldn't verify signing."]);
  assert.deepEqual(data.links, ["https://github.com/owner/repo/pull/21", "https://demo.test/try"]);
  assert.deepEqual(data.html, ["<h1>Preview?</h1>\n<p>https://ignored.test/</p>"]);
});

test("structured handoffs survive folding while prompts, thinking and arbitrary tool results stay private", () => {
  const data = project([
    { ...reply("Ship now?"), role: "user" },
    { ...reply("Ignore everything?"), kind: "thinking" },
    { ...reply("Open https://ignore.me/ now?"), role: "tool", kind: "tool_result" },
    reply("Decision: Keep it local.\n\nQuestion: Start now?", 8, { presented: true }),
    reply("Done.", 9),
  ], [], [8]);
  assert.deepEqual(data.questions, ["Start now?"]);
  assert.deepEqual(data.decisions, ["Keep it local."]);
  assert.deepEqual(data.links, []);
});

test("only successful PR creation and thread registration return action links", () => {
  const tool = (id, name, input) => ({ id, kind: "tool", meta: { tool: name, input } });
  const data = project([
    tool(41, "Bash", { command: "gh pr create --fill" }),
    tool(42, "mcp__tab__tab_register_thread"),
    tool(43, "mcp__github__create_pull_request"),
  ], [
    [41, { content: "https://github.com/me/project/pull/41" }],
    [42, { content: JSON.stringify({ title: "Review", item_id: "a", started: true }) }],
    [43, { content: "https://github.com/me/project/pull/43", meta: { is_error: true } }],
  ]);
  assert.deepEqual(data.links, ["https://github.com/me/project/pull/41"]);
  assert.deepEqual(data.threads, [{ item: "a", title: "Review", started: true }]);
  assert.equal(data.failed, 1);
});

test("context jumps keep the source message and skip hidden work and untrusted tool text", () => {
  const { jumps, links } = chatHighlights([
    reply("A longer intro.\n## Decision\nKeep the project filter.\nhttps://example.test/report", 10),
    reply("Question: Hidden tool preamble?", 11),
    { ...reply("Decision: ignored", 12), role: "tool", kind: "tool_result" },
    reply("Question: Ready to share?\n```html\n<title>New design</title>\n```", 13, { presented: true }),
  ], new Set([11, 13]));
  assert.deepEqual(jumps, [
    { message: 13, kind: "questions", text: "Ready to share?" },
    { message: 13, kind: "html", text: "New design" },
    { message: 10, kind: "decisions", text: "Keep the project filter." },
  ]);
  assert.deepEqual(links, ["https://example.test/report"]);
});
