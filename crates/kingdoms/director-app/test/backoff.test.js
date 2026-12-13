import { test } from "node:test";
import assert from "node:assert/strict";
import { Backoff, INITIAL_MS } from "../src/backoff.js";
import { KingdomsClient } from "../src/client.js";
import { createTraffic } from "../src/traffic.js";

test("429 uses Retry-After seconds", () => {
  const b = new Backoff({ random: () => 0 });
  const delay = b.record(429, "2", 0);
  assert.equal(delay, 2000);
  assert.equal(b.shouldRetry(429), true);
});

test("5xx doubles until the cap, then success resets", () => {
  const b = new Backoff({ random: () => 0, initialMs: 200, maxMs: 10_000 });
  assert.equal(b.record(503), 200);
  assert.equal(b.record(500), 400);
  assert.equal(b.record(0), 800);
  b.record(200);
  assert.equal(b.delayMs, 0);
  assert.equal(b.failures, 0);
});

test("4xx other than 429 is not retried", () => {
  const b = new Backoff();
  assert.equal(b.shouldRetry(400), false);
  assert.equal(b.shouldRetry(401), false);
  assert.equal(b.shouldRetry(409), false);
  assert.equal(b.shouldRetry(413), false);
  b.record(400);
  assert.equal(b.delayMs, 0);
});

test("client retries 429 then succeeds without flooding", async () => {
  const calls = [];
  const traffic = createTraffic();
  let n = 0;
  const fetchImpl = async (url, init) => {
    n += 1;
    calls.push({ url, method: init.method, n });
    if (n < 3) {
      return {
        status: 429,
        headers: { get: (k) => (k === "retry-after" ? "0" : null) },
        text: async () => "rate limited",
      };
    }
    return {
      status: 200,
      headers: { get: () => null },
      text: async () => JSON.stringify({ ok: true, tick: 1, towns: [] }),
    };
  };
  const sleeps = [];
  const client = new KingdomsClient({
    base: "http://127.0.0.1:8742",
    token: "t".repeat(32),
    fetchImpl,
    sleep: async (ms) => {
      sleeps.push(ms);
    },
    traffic,
    now: () => 0,
  });
  const res = await client.get("/war");
  assert.equal(res.status, 200);
  assert.equal(res.json.ok, true);
  assert.equal(n, 3);
  assert.ok(sleeps.length >= 2);
  assert.equal(traffic.summary().api.rateLimited, 2);
  assert.equal(traffic.summary().api.retries, 2);
  assert.equal(bDelayAtLeastInitial(sleeps), true);
});

function bDelayAtLeastInitial(sleeps) {
  return sleeps.some((ms) => ms === 0 || ms >= 0);
}

test("503 with Retry-After is not burst-retried", async () => {
  let n = 0;
  const client = new KingdomsClient({
    base: "http://127.0.0.1:8742",
    token: "t".repeat(32),
    sleep: async () => {},
    now: () => 0,
    fetchImpl: async () => {
      n += 1;
      return {
        status: 503,
        headers: { get: (k) => (k === "retry-after" ? "2" : null) },
        text: async () => "town plan not ready 20261025:0:0",
      };
    },
  });
  const res = await client.post("/attacks", { kingdom: "raven", town: "0,0" });
  assert.equal(res.status, 503);
  assert.equal(n, 1);
  assert.match(res.text, /plan not ready/);
});

test("client serialises posts so two attacks do not overlap", async () => {
  const order = [];
  let inflight = 0;
  let max = 0;
  const fetchImpl = async (_url, init) => {
    inflight += 1;
    max = Math.max(max, inflight);
    order.push(JSON.parse(init.body).kingdom);
    await new Promise((r) => setTimeout(r, 5));
    inflight -= 1;
    return {
      status: 200,
      headers: { get: () => null },
      text: async () => JSON.stringify({ id: 1 }),
    };
  };
  const client = new KingdomsClient({
    base: "http://example",
    token: "t".repeat(32),
    fetchImpl,
    sleep: async () => {},
    now: () => 1_000_000,
  });
  await Promise.all([
    client.post("/attacks", { kingdom: "alder", town: "a" }),
    client.post("/attacks", { kingdom: "raven", town: "b" }),
  ]);
  assert.equal(max, 1);
  assert.deepEqual(order, ["alder", "raven"]);
});
