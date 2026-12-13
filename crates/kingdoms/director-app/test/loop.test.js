import { test } from "node:test";
import assert from "node:assert/strict";
import { Director } from "../src/loop.js";
import { KingdomsClient } from "../src/client.js";
import { signatureHeader } from "../src/hmac.js";
import { createTraffic } from "../src/traffic.js";
import { createLlm } from "../src/llm.js";
import { DecisionTrace } from "../src/trace.js";

const SECRET = "webhook-secret-for-tests-32ch";
const TOKEN = "a".repeat(32);
const NOW = 1_700_000_000;

function towns() {
  return [
    { id: "seed:0:0", owner: "alder", raid_active: false, defenders: 20 },
    { id: "seed:0:1", owner: "raven", raid_active: false, defenders: 8 },
  ];
}

function mockFetch(state) {
  return async (url, init) => {
    const path = new URL(url).pathname;
    const method = init.method || "GET";
    state.calls.push({ method, path, body: init.body });
    if (method === "GET" && path === "/war") {
      return json(200, { tick: 12, towns: state.towns, scores: {}, webhook: {} });
    }
    if (method === "GET" && path === "/kingdoms") {
      return json(200, {
        kingdoms: [
          { id: "alder", score: 1, towns: 1, garrison: 20 },
          { id: "raven", score: 0, towns: 1, garrison: 8 },
          { id: "pillager", score: 0, towns: 0, garrison: 0 },
        ],
      });
    }
    if (method === "POST" && path === "/attacks") {
      const body = JSON.parse(init.body);
      state.attacks.push(body);
      const town = state.towns.find((t) => t.id === body.town);
      if (town) {
        town.raid_active = true;
        town.raid_side = body.kingdom;
        town.raiders = body.size;
      }
      return json(200, { id: state.attacks.length, town: body.town, size: body.size });
    }
    if (method === "POST" && path === "/chat") {
      const body = JSON.parse(init.body);
      state.chat.push(body);
      return json(200, { ok: true, ...body });
    }
    return json(404, {});
  };
}

function json(status, obj) {
  return {
    status,
    headers: { get: () => null },
    text: async () => JSON.stringify(obj),
  };
}

function directorWith(state) {
  const traffic = createTraffic();
  const client = new KingdomsClient({
    base: "http://127.0.0.1:8742",
    token: TOKEN,
    fetchImpl: mockFetch(state),
    sleep: async () => {},
    traffic,
    now: () => 1,
  });
  const trace = new DecisionTrace("");
  const dir = new Director({
    client,
    secret: SECRET,
    traffic,
    llm: createLlm({ mock: async () => "Hold the gate, traveller." }),
    trace,
    nowSecs: () => NOW,
    nowMs: () => NOW * 1000,
  });
  return { dir, traffic, trace, state };
}

test("bad HMAC is 401 and does not update the model", async () => {
  const { dir, traffic } = directorWith({
    towns: towns(),
    calls: [],
    attacks: [],
    chat: [],
  });
  const body = JSON.stringify({
    event: "raid_started",
    id: "n1",
    ts: NOW,
  });
  const res = await dir.ingest(body, "sha256=00");
  assert.equal(res.status, 401);
  assert.equal(traffic.summary().webhooks.badSignature, 1);
  assert.equal(dir.model.events.length, 0);
});

test("expired and replayed envelopes are rejected", async () => {
  const { dir } = directorWith({
    towns: towns(),
    calls: [],
    attacks: [],
    chat: [],
  });
  const fresh = JSON.stringify({
    event: "town_captured",
    id: "cap-1",
    ts: NOW,
    note: "seed:0:1 captured by alder",
  });
  const header = await signatureHeader(SECRET, fresh);
  assert.equal((await dir.ingest(fresh, header)).status, 200);
  const replay = await dir.ingest(fresh, header);
  assert.equal(replay.status, 200);
  assert.equal(replay.duplicate, true);
  assert.equal(dir.model.events.length, 1);

  const old = JSON.stringify({
    event: "town_captured",
    id: "cap-old",
    ts: NOW - 10_000,
  });
  const oldHeader = await signatureHeader(SECRET, old);
  assert.equal((await dir.ingest(old, oldHeader)).status, 401);
});

test("decision loop launches an attack with an explainable trace and answers chat", async () => {
  const state = { towns: towns(), calls: [], attacks: [], chat: [] };
  const { dir, trace } = directorWith(state);

  const chatBody = JSON.stringify({
    event: "player_chat",
    id: "chat-1",
    ts: NOW,
    player: "Ryan",
    message: "who is attacking?",
  });
  const chatHeader = await signatureHeader(SECRET, chatBody);
  assert.equal((await dir.ingest(chatBody, chatHeader)).status, 200);

  const out = await dir.tick();
  assert.ok(out.decisions.length >= 1);
  assert.ok(state.attacks.length >= 1);
  assert.equal(state.attacks[0].kingdom, "alder");
  assert.equal(state.attacks[0].town, "seed:0:1");
  assert.ok(state.attacks[0].size >= 16);
  assert.ok(state.attacks[0].defenders >= state.attacks[0].size);
  assert.ok(state.chat.some((c) => c.name === "Marshal"));
  assert.ok(state.chat.some((c) => /Hold the gate/.test(c.message)));
  assert.ok(state.chat.some((c) => c.name === "Sir Aldric"));
  const dumped = trace.dump();
  assert.match(dumped, /"kind":"decision"/);
  assert.match(dumped, /seed:0:1/);
  assert.match(dumped, /reasons/);
});

test("plan-not-ready 503 does not start the attack cooldown", async () => {
  let attacks = 0;
  const state = { towns: towns(), calls: [], attacks: [], chat: [] };
  const traffic = createTraffic();
  const client = new KingdomsClient({
    base: "http://127.0.0.1:8742",
    token: TOKEN,
    sleep: async () => {},
    traffic,
    now: () => 1,
    fetchImpl: async (url, init) => {
      const path = new URL(url).pathname;
      const method = init.method || "GET";
      if (method === "GET" && path === "/war") {
        return json(200, {
          tick: 1,
          towns: [
            { id: "seed:0:0", owner: "alder", raid_active: false, defenders: 20 },
          ],
          scores: {},
          webhook: {},
        });
      }
      if (method === "GET" && path === "/kingdoms") {
        return json(200, { kingdoms: [] });
      }
      if (method === "POST" && path === "/attacks") {
        attacks += 1;
        if (attacks === 1) {
          return {
            status: 503,
            headers: { get: () => "2" },
            text: async () => "town plan not ready 20261025:0:0",
          };
        }
        state.attacks.push(JSON.parse(init.body));
        return json(200, { id: 1, town: "seed:0:1", size: 24 });
      }
      if (method === "POST" && path === "/chat") {
        return json(200, { ok: true });
      }
      return json(404, {});
    },
  });
  const dir = new Director({
    client,
    secret: SECRET,
    traffic,
    llm: createLlm({ mock: async () => "x" }),
    trace: new DecisionTrace(""),
    nowSecs: () => NOW,
    nowMs: () => NOW * 1000,
  });
  const first = await dir.tick();
  assert.equal(first.results[0].status, 503);
  assert.equal(dir.launched.length, 0);
  const second = await dir.tick();
  assert.equal(second.results[0].status, 200);
  assert.equal(dir.launched.length, 1);
});

test("empty /war does not probe town 0,0", async () => {
  const state = { towns: [], calls: [], attacks: [], chat: [] };
  const { dir, trace } = directorWith(state);
  const out = await dir.tick();
  assert.equal(state.attacks.length, 0);
  assert.equal((out.decisions || []).length, 0);
  assert.match(trace.dump(), /waiting for plan cache/);
});

test("409 already resolved refreshes /war and does not retry that town", async () => {
  const warTowns = [
    { id: "seed:0:0", owner: "alder", raid_active: false, defenders: 20 },
  ];
  let attacks = 0;
  const traffic = createTraffic();
  const client = new KingdomsClient({
    base: "http://127.0.0.1:8742",
    token: TOKEN,
    sleep: async () => {},
    traffic,
    now: () => 1,
    fetchImpl: async (url, init) => {
      const path = new URL(url).pathname;
      const method = init.method || "GET";
      if (method === "GET" && path === "/war") {
        return json(200, { tick: 1, towns: warTowns, scores: {}, webhook: {} });
      }
      if (method === "GET" && path === "/kingdoms") {
        return json(200, { kingdoms: [] });
      }
      if (method === "POST" && path === "/attacks") {
        attacks += 1;
        warTowns[0].owner = "raven";
        return {
          status: 409,
          headers: { get: () => null },
          text: async () => "20261025:0:0 capital already resolved",
        };
      }
      if (method === "POST" && path === "/chat") {
        return json(200, { ok: true });
      }
      return json(404, {});
    },
  });
  const dir = new Director({
    client,
    secret: SECRET,
    traffic,
    llm: createLlm({ mock: async () => "x" }),
    trace: new DecisionTrace(""),
    nowSecs: () => NOW,
    nowMs: () => NOW * 1000,
  });
  const first = await dir.tick();
  assert.equal(first.results[0].status, 409);
  assert.equal(dir.blockedTowns.has("seed:0:0"), true);
  const second = await dir.tick();
  assert.equal(attacks, 1);
  assert.equal((second.results || []).length, 0);
});
