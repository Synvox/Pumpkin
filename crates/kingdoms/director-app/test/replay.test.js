import { test } from "node:test";
import assert from "node:assert/strict";
import { ReplayGuard } from "../src/replay.js";

test("accepts a fresh id inside the window", () => {
  let now = 1_000_000;
  const g = new ReplayGuard({ windowSecs: 300, now: () => now });
  const ev = { id: "evt-1", ts: now };
  assert.deepEqual(g.accept(ev), { ok: true });
});

test("rejects a missing timestamp", () => {
  const g = new ReplayGuard({ now: () => 1_000_000 });
  assert.equal(g.accept({ id: "evt-1" }).reason, "missing ts");
  assert.equal(g.accept({ id: "evt-1", ts: 0 }).ok, false);
});

test("rejects a missing id", () => {
  const g = new ReplayGuard({ now: () => 1_000_000 });
  assert.equal(g.accept({ ts: 1_000_000 }).reason, "missing id");
});

test("rejects an expired envelope", () => {
  const now = 1_000_000;
  const g = new ReplayGuard({ windowSecs: 60, now: () => now });
  assert.equal(g.accept({ id: "old", ts: now - 61 }).reason, "expired");
  assert.equal(g.accept({ id: "future", ts: now + 61 }).reason, "expired");
  assert.equal(g.accept({ id: "ok", ts: now - 60 }).ok, true);
});

test("rejects a replayed id", () => {
  let now = 1_000_000;
  const g = new ReplayGuard({ windowSecs: 300, now: () => now });
  const ev = { id: "evt-1", ts: now };
  assert.equal(g.accept(ev).ok, true);
  assert.equal(g.accept(ev).reason, "replay");
  assert.equal(g.accept({ ...ev, ts: now + 1 }).reason, "replay");
});

test("expires old ids so they can be reused after the window", () => {
  let now = 1_000_000;
  const g = new ReplayGuard({ windowSecs: 30, now: () => now });
  assert.equal(g.accept({ id: "evt-1", ts: now }).ok, true);
  now += 31;
  assert.equal(g.accept({ id: "evt-1", ts: now }).ok, true);
});
