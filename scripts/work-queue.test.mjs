// node --experimental-strip-types --test scripts/work-queue.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { groupQueue, progressFor } from "../src/modules/work/queueGroups.ts";
import { nest } from "../src/modules/work/followups.ts";

const task = (id, extra) => ({ id, kind: "tab.task", state: "open", occurred_at: "2026-05-01", created_at: "2026-05-01", ...extra });
const activity = status => status && ({ status, updated_at: "2026-06-08" });
const workflow = state => state && ({ state, at: "2026-06-07" });
const lane = (status, state, context, unread = false, pinned = false) =>
  progressFor(task("a"), activity(status), workflow(state), context, unread, pinned)?.lane;

test("decisions and failures take precedence over running work", () => {
  assert.equal(lane("working", "waiting_for_you"), "attention");
  assert.equal(lane("failed", "running"), "attention");
  assert.equal(lane("monitoring", "failed"), "attention");
  assert.equal(lane("needs_input"), "attention");
  assert.equal(lane("working", undefined, [{waiting_on: "you"}]), "attention");
  assert.equal(lane("idle", "running", [], true), "attention");
  assert.equal(lane("working", "done"), "running");
  assert.equal(lane("idle", "waiting_on_agent"), "running");
  assert.equal(lane("monitoring"), "running");
});

test("read chats stay within reach until closed, and pins work without a chat", () => {
  assert.equal(lane("idle", undefined, [], true), "attention");
  assert.equal(lane("idle"), "resume");
  assert.equal(lane(undefined, "held_back"), "resume");
  assert.equal(lane(undefined, "done"), undefined);
  assert.equal(lane(undefined, undefined, [], false, true), "resume");
  for (const state of ["snoozed", "done"]) {
    assert.equal(progressFor(task("x", {state}), activity("idle"), null, [], true, true), undefined);
  }
});

test("active follow-ups appear exactly once outside collapsed parents with their own children", () => {
  const items = [task("parent"), task("step", { parent_id: "parent" }), task("child", { parent_id: "step" })];
  const { top, children } = nest(items, id => id === "step");
  assert.deepEqual(top.map(i => i.id), ["parent", "step"]);
  assert.equal(children.has("parent"), false);
  assert.deepEqual(children.get("step").map(i => i.id), ["child"]);
  assert.equal(nest(items).top.length, 1);
});

test("pins, latest activity, dependencies and inbox urgency determine the order", () => {
  const items = [task("old"), task("today"), task("new"), task("run"), task("check"), task("pin"),
    task("urgent", {ranking: {urgency:"now"}}), task("blocked", {blocked_by:["old"]})];
  const p = new Map([["old", "resume", "01"], ["new", "resume", "03"], ["pin", "resume", "02"],
    ["blocked", "resume", "04"], ["check", "attention", "01"], ["run", "running", "05"]]
    .map(([id, lane, at]) => [id, { lane, at, pinned: id === "pin" }]));
  const groups = groupQueue(items, p);
  assert.deepEqual(groups.map(g => g.kind), ["attention", "running", "resume", "now", "today"]);
  assert.deepEqual(groups.flatMap(g => g.items.map(i => i.id)), ["check", "run", "pin", "new", "old", "blocked", "urgent", "today"]);
});
