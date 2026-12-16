import test from "node:test";
import assert from "node:assert/strict";
import { groupByHarness, liveWindows, remainingPct } from "../src/modules/usage/limits.ts";

test("each ring shows the remaining share of its tightest unexpired limit", () => {
  const now = Date.parse("2026-12-16T09:00:00Z");
  const plan = (agent, utilization, hours) => ({ agent, utilization, resets_at: new Date(now + hours * 3600_000).toISOString() });
  const windows = [plan("a", .8, 8), plan("a", .2, 5), plan("a", .95, -1), plan("b", .5, 4), plan("b", .5, 1), plan("c", null, 3)];
  const groups = groupByHarness(liveWindows(windows, now), [{ id: "b" }, { id: "a" }]);
  assert.deepEqual(groups.map(g => [g.agent, g.leftPct]), [["b", 50], ["a", 20]]);
  assert.equal(groups[0].tightest.resets_at, windows[4].resets_at);
  assert.equal(liveWindows(windows, now + 9 * 3600_000).length, 0);
  assert.equal(remainingPct(1.1), 0);
  assert.equal(remainingPct(-.1), 100);
});
