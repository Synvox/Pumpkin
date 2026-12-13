import { test } from "node:test";
import assert from "node:assert/strict";
import {
  buildMapView,
  publicMapPayload,
  MAP_STALE_MS,
  captureBarWidth,
  layoutMap,
  labelBox,
  boxesOverlap,
  boundsOf,
} from "../src/map-view.js";
import { createApp } from "../src/server.js";
import { KingdomsClient } from "../src/client.js";
import { createTraffic } from "../src/traffic.js";
import { DecisionTrace } from "../src/trace.js";
import { WarModel } from "../src/model.js";

const TOKEN = "a".repeat(32);
const NOW = 1_700_000_000_000;

function warTowns() {
  return [
    {
      id: "20261025:0:0",
      kingdom: "alder",
      owner: "alder",
      alarm: false,
      raid_active: false,
      keep: { x: 1268, z: 665 },
      gate: { x: 1504, z: 597 },
      gates: [
        { kind: "town", x: 1504, z: 597 },
        { kind: "castle", x: 1327, z: 669 },
      ],
      flag: { x: 1268, z: 665 },
      defenders: 26,
      occupy_hold: 0,
      occupy_need: 3,
    },
    {
      id: "20261025:0:1",
      kingdom: "raven",
      owner: "raven",
      alarm: true,
      raid_active: true,
      raid_side: "alder",
      gate_breached: true,
      keep: { x: 200, z: 40 },
      gate: { x: 180, z: 10 },
      gates: [{ kind: "town", x: 180, z: 10 }],
      flag: { x: 200, z: 40 },
      camp: { x: 40, z: -80 },
      column: { x: 120, z: -10 },
      defenders: 12,
      raiders: 24,
      defenders_killed: 4,
      raiders_killed: 2,
      occupy_hold: 40,
      occupy_need: 3,
      live: true,
    },
  ];
}

test("view-model keeps only real towns, camps and columns", () => {
  const view = buildMapView({
    war: { tick: 99, scores: { alder: 1, raven: 0, pillager: 0 }, towns: warTowns() },
    kingdoms: [{ id: "alder", score: 1, towns: 1, garrison: 26 }],
    events: [
      { event: "raid_started", tick: 10, note: "20261025:0:1 raid 1 size 24", x: 40, z: -80 },
      { event: "gate_breached", tick: 40, note: "20261025:0:1 ram breached", x: 180, z: 10 },
      { event: "player_chat", player: "Ryan", message: "hi" },
    ],
    decisions: [
      {
        kind: "decision",
        at: "2026-01-01T00:00:00.000Z",
        kingdom: "alder",
        town: "20261025:0:1",
        size: 24,
        reasons: ["quiet (raid_active=false)", "garrison 12"],
        explain: "alder marches on 20261025:0:1",
      },
    ],
    updatedAt: NOW,
    now: NOW + 1_000,
  });
  assert.equal(view.source.state, "live");
  assert.equal(view.tick, 99);
  assert.equal(view.towns.length, 2);
  assert.equal(view.towns[0].capital, true);
  assert.equal(view.towns[0].garrison, 26);
  assert.equal(view.towns[0].gates.length, 2);
  assert.equal(view.raids.length, 1);
  assert.deepEqual(view.raids[0].camp, { x: 40, z: -80 });
  assert.deepEqual(view.raids[0].column, { x: 120, z: -10 });
  assert.equal(view.raids[0].gateBreached, true);
  assert.equal(view.raids[0].raidersKilled, 2);
  assert.equal(view.timeline.length, 2);
  assert.equal(view.timeline[0].event, "raid_started");
  assert.equal(view.decisions[0].kind, "decision");
  assert.ok(view.decisions[0].reasons.includes("garrison 12"));
});

test("raided town never shows garrison 0 while defenders exist", () => {
  const view = buildMapView({
    war: {
      tick: 50,
      towns: [
        {
          id: "20261025:0:0",
          owner: "alder",
          raid_active: true,
          raid_side: "raven",
          live: true,
          alarm: true,
          keep: { x: 1268, z: 665 },
          flag: { x: 1268, z: 665 },
          camp: { x: 1580, z: 457 },
          defenders: 0,
          garrison: 26,
          defenders_alive: 0,
          raiders: 0,
          army: 41,
          occupy_hold: 40,
          occupy_need: 3,
          hold_ticks: 200,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  assert.equal(view.towns.length, 1);
  assert.equal(view.towns[0].garrison, 26);
  assert.notEqual(view.towns[0].garrison, 0);
  assert.equal(view.towns[0].defendersAlive, 0);
  assert.equal(view.towns[0].alarm, true);
  assert.equal(view.towns[0].occupyHold, 40);
  assert.equal(view.raids.length, 1);
  assert.equal(view.raids[0].mustering, true);
  assert.equal(view.raids[0].army, 41);
  assert.equal(view.raids[0].defenders, 26);
});

test("1759/3 is never a capture progress fraction", () => {
  const view = buildMapView({
    war: {
      hold_ticks: 200,
      towns: [
        {
          id: "20261025:0:0",
          owner: "alder",
          keep: { x: 1268, z: 665 },
          flag: { x: 1278, z: 656 },
          occupy_hold: 1759,
          occupy_need: 3,
          hold_ticks: 200,
          occupy_ticks: 200,
          retake_hold: 0,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  const t = view.towns[0];
  assert.equal(t.holdTicks, 200);
  assert.equal(t.occupyNeed, 3);
  assert.equal(t.occupyHold, 1759);
  assert.equal(t.barWidth, 1);
  assert.equal(t.capturePct, 1);
  assert.equal(captureBarWidth(1759, 200), 1);
  assert.equal(captureBarWidth(40, 200), 0.2);
  assert.equal(captureBarWidth(0, 200), 0);
  assert.match(t.captureCaption, /capturing 100%/);
  assert.match(t.captureCaption, /needs 3 on the plate/);
  assert.doesNotMatch(t.captureCaption, /1759/);
  assert.doesNotMatch(t.caption, /1759\/3/);
  assert.doesNotMatch(t.caption, /hold 1759/);
});

test("capture bar width is occupy_hold over hold_ticks clamped to 0..1", () => {
  assert.equal(captureBarWidth(76, 200), 0.38);
  assert.equal(captureBarWidth(200, 200), 1);
  assert.equal(captureBarWidth(400, 200), 1);
  assert.equal(captureBarWidth(1759, 3), 1);
});

test("capture_progress webhook does not treat 1759/3 as occupy_hold/occupy_need", () => {
  const model = new WarModel();
  model.applyWar({
    hold_ticks: 200,
    towns: [
      {
        id: "20261025:0:0",
        keep: { x: 1268, z: 665 },
        occupy_hold: 0,
        occupy_need: 3,
        retake_hold: 0,
        hold_ticks: 200,
        flag_status: "reclaiming",
      },
    ],
  });
  model.applyEvent({
    event: "capture_progress",
    town: "20261025:0:0",
    actor: 1759,
    other: 3,
    note: "20261025:0:0 flag capture 1759/200",
  });
  const t = model.war.towns[0];
  assert.equal(t.occupy_hold, 0);
  assert.equal(t.occupy_need, 3);
  assert.equal(t.hold_ticks, 200);
  assert.equal(t.retake_hold, 1759);
  const view = buildMapView({ war: { towns: model.war.towns, hold_ticks: 200 }, updatedAt: NOW, now: NOW });
  assert.equal(view.towns[0].occupyHold, 0);
  assert.equal(view.towns[0].barWidth, 1);
  assert.match(view.towns[0].captureCaption, /reclaiming 100%/);
  assert.doesNotMatch(view.towns[0].caption, /1759\/3/);
});

test("single-town peacetime uses a 480 min span; a camp drops the floor", () => {
  const peace = buildMapView({
    war: {
      towns: [
        {
          id: "20261025:0:0",
          owner: "alder",
          keep: { x: 1268, z: 665 },
          flag: { x: 1268, z: 665 },
          defenders: 16,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  const pb = boundsOf(peace);
  assert.ok(pb.maxX - pb.minX >= 480, `peace dx ${pb.maxX - pb.minX}`);
  const siege = buildMapView({
    war: {
      towns: [
        {
          id: "20261025:0:0",
          owner: "alder",
          raid_active: true,
          live: true,
          keep: { x: 1268, z: 665 },
          flag: { x: 1268, z: 665 },
          camp: { x: 1580, z: 457 },
          column: { x: 1400, z: 560 },
          raiders: 18,
          defenders: 52,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  const sb = boundsOf(siege);
  assert.ok(sb.maxX - sb.minX < pb.maxX - pb.minX, `siege should zoom in ${sb.maxX - sb.minX} vs peace ${pb.maxX - pb.minX}`);
});

test("labels miss marker glyphs and stay inside the plot", () => {
  const view = buildMapView({
    war: {
      hold_ticks: 200,
      towns: [
        {
          id: "20261025:0:0",
          owner: "alder",
          alarm: true,
          raid_active: true,
          live: true,
          keep: { x: 1268, z: 665 },
          flag: { x: 1278, z: 656 },
          camp: { x: 1580, z: 457 },
          column: { x: 1400, z: 560 },
          garrison: 52,
          defenders: 52,
          defenders_alive: 52,
          raiders: 18,
          occupy_hold: 76,
          occupy_need: 3,
          hold_ticks: 200,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  const laid = layoutMap(view);
  assert.ok(laid.labels.length >= 2);
  for (const lab of laid.labels) {
    const box = labelBox(lab);
    assert.ok(box.x >= 11.5, `left clip ${lab.text} x=${box.x}`);
    assert.ok(box.y >= 11.5, `top clip ${lab.text} y=${box.y}`);
    assert.ok(box.x + box.w <= laid.plot.w - 11.5, `right clip ${lab.text}`);
    assert.ok(box.y + box.h <= laid.plot.h - 11.5, `bottom clip ${lab.text}`);
    for (const m of laid.markers) {
      assert.equal(
        boxesOverlap(box, m, 0),
        false,
        `label "${lab.text}" hits a marker`,
      );
    }
  }
});

test("live raid with no living raiders is mustering, not 0 vs N", () => {
  const view = buildMapView({
    war: {
      towns: [
        {
          id: "20261025:0:-1",
          owner: "raven",
          raid_active: true,
          raid_side: "pillager",
          live: true,
          keep: { x: 748, z: -974 },
          flag: { x: 738, z: -970 },
          camp: { x: 493, z: -1045 },
          garrison: 7,
          defenders: 7,
          defenders_alive: 7,
          raiders: 0,
          army: 24,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  assert.equal(view.raids[0].mustering, true);
  assert.equal(view.raids[0].raiders, 0);
  assert.equal(view.towns[0].garrison, 7);
});

test("town_alarm webhook marks ALARM even if /war lags", () => {
  const view = buildMapView({
    war: {
      towns: [
        {
          id: "20261025:0:0",
          owner: "alder",
          alarm: false,
          keep: { x: 1, z: 1 },
          flag: { x: 1, z: 1 },
          defenders: 16,
        },
      ],
    },
    events: [
      {
        event: "town_alarm",
        note: "20261025:0:0 alarm",
        ts: Math.floor(NOW / 1000),
      },
    ],
    updatedAt: NOW,
    now: NOW + 1_000,
  });
  assert.equal(view.towns[0].alarm, true);
});

test("repeated skips collapse so attacks stay on the counsel", () => {
  const decisions = [];
  for (let i = 0; i < 20; i++) {
    decisions.push({
      kind: "skip",
      explain: "no quiet enemy town",
      at: `2026-01-01T00:00:${String(i).padStart(2, "0")}.000Z`,
    });
  }
  decisions.push({
    kind: "decision",
    explain: "raven marches on 20261025:0:0",
    town: "20261025:0:0",
    at: "2026-01-01T00:01:00.000Z",
  });
  decisions.push({
    kind: "attack",
    explain: "attack raven 20261025:0:0",
    town: "20261025:0:0",
    at: "2026-01-01T00:01:01.000Z",
  });
  const view = buildMapView({
    war: { towns: [] },
    decisions,
    updatedAt: NOW,
    now: NOW,
  });
  const skips = view.decisions.filter((d) => d.kind === "skip");
  assert.equal(skips.length, 1, `too many skips: ${skips.length}`);
  assert.equal(skips[0].repeat, 20);
  assert.ok(view.decisions.some((d) => d.kind === "attack"));
  assert.ok(view.decisions.some((d) => d.kind === "decision"));
  assert.ok(view.decisions.length < 20);
});

test("abstract raids do not invent a column", () => {
  const view = buildMapView({
    war: {
      tick: 1,
      towns: [
        {
          id: "seed:1:0",
          owner: "raven",
          raid_active: true,
          raid_side: "alder",
          keep: { x: 10, z: 10 },
          flag: { x: 10, z: 10 },
          camp: { x: 0, z: 0 },
          defenders: 8,
          raiders: 16,
          live: false,
        },
      ],
    },
    updatedAt: NOW,
    now: NOW,
  });
  assert.equal(view.raids.length, 1);
  assert.equal(view.raids[0].column, null);
  assert.deepEqual(view.raids[0].camp, { x: 0, z: 0 });
});

test("unreachable and stale reports keep a timestamp", () => {
  const none = buildMapView({ war: { towns: [] }, updatedAt: 0, now: NOW });
  assert.equal(none.source.state, "unreachable");
  assert.equal(none.source.asOf, null);
  assert.match(none.source.message, /scouts/i);

  const stale = buildMapView({
    war: { tick: 3, towns: warTowns() },
    updatedAt: NOW - MAP_STALE_MS - 1,
    now: NOW,
  });
  assert.equal(stale.source.state, "stale");
  assert.equal(stale.source.asOf, NOW - MAP_STALE_MS - 1);
  assert.ok(stale.source.asOfIso);
  assert.equal(stale.towns.length, 2);

  const lost = buildMapView({
    war: { tick: 3, towns: warTowns() },
    updatedAt: NOW - MAP_STALE_MS - 5,
    now: NOW,
    error: "GET /war 0",
  });
  assert.equal(lost.source.state, "unreachable");
  assert.match(lost.source.message, /GET \/war 0/);
});

test("town_captured of the capital is capital_captured on the timeline", () => {
  const view = buildMapView({
    war: { towns: [] },
    events: [
      { event: "town_captured", note: "20261025:0:0 captured by raven", tick: 200 },
      { event: "town_captured", note: "20261025:1:0 captured by alder", tick: 201 },
    ],
    updatedAt: NOW,
    now: NOW,
  });
  assert.equal(view.timeline[0].event, "capital_captured");
  assert.equal(view.timeline[1].event, "town_captured");
});

test("public payload never includes bearer tokens or webhook secrets", () => {
  const view = buildMapView({
    war: { tick: 1, towns: warTowns(), token: "should-not-matter" },
    updatedAt: NOW,
    now: NOW,
  });
  const json = JSON.stringify(publicMapPayload(view));
  assert.doesNotMatch(json, /KINGDOMS_HTTP_TOKEN/);
  assert.doesNotMatch(json, /Bearer /);
  assert.doesNotMatch(json, /webhook-secret/);
});

test("GET /map.json is public, read-only, and uses the view-model", async () => {
  const traffic = createTraffic();
  const client = new KingdomsClient({
    base: "http://127.0.0.1:8742",
    token: TOKEN,
    fetchImpl: async () => ({
      status: 200,
      headers: { get: () => null },
      text: async () =>
        JSON.stringify({ tick: 12, towns: warTowns(), scores: { alder: 2 } }),
    }),
    sleep: async () => {},
    traffic,
    now: () => 1,
  });
  const app = createApp({
    skipTokenCheck: true,
    config: { token: TOKEN, secret: TOKEN, bind: "127.0.0.1:0", quiet: true },
    client,
    traffic,
    trace: new DecisionTrace(""),
  });
  app.director.model.applyWar({ tick: 12, towns: warTowns(), scores: { alder: 2 } });
  app.trace.line({
    kind: "decision",
    kingdom: "raven",
    town: "20261025:0:0",
    reasons: ["garrison 26"],
    explain: "raven marches on 20261025:0:0",
  });
  await new Promise((resolve, reject) => {
    app.server.listen(0, "127.0.0.1", (err) => (err ? reject(err) : resolve()));
  });
  const { port } = app.server.address();
  try {
    const html = await fetch(`http://127.0.0.1:${port}/map`);
    assert.equal(html.status, 200);
    assert.match(await html.text(), /War Map of Alder and Raven/);

    const res = await fetch(`http://127.0.0.1:${port}/map.json`);
    assert.equal(res.status, 200);
    const body = await res.json();
    assert.equal(body.source.state, "live");
    assert.equal(body.towns.length, 2);
    assert.equal(body.raids.length, 1);
    assert.equal(body.raids[0].column.x, 120);
    assert.ok(body.decisions.some((d) => d.kind === "decision"));
    const dumped = JSON.stringify(body);
    assert.doesNotMatch(dumped, new RegExp(TOKEN));
    assert.doesNotMatch(dumped, /KINGDOMS_HTTP_TOKEN/);
    assert.equal(body.attacks, undefined);
    assert.ok(!("token" in body));
  } finally {
    await new Promise((r) => app.server.close(r));
  }
});

test("GET /map.json says unreachable when the server has never answered", async () => {
  const app = createApp({
    skipTokenCheck: true,
    config: { token: TOKEN, secret: TOKEN, bind: "127.0.0.1:0", quiet: true },
    client: new KingdomsClient({
      base: "http://127.0.0.1:9",
      token: TOKEN,
      fetchImpl: async () => {
        throw new Error("offline");
      },
      sleep: async () => {},
      now: () => 1,
    }),
    traffic: createTraffic(),
    trace: new DecisionTrace(""),
  });
  await new Promise((resolve, reject) => {
    app.server.listen(0, "127.0.0.1", (err) => (err ? reject(err) : resolve()));
  });
  const { port } = app.server.address();
  try {
    const res = await fetch(`http://127.0.0.1:${port}/map.json`);
    const body = await res.json();
    assert.equal(body.source.state, "unreachable");
    assert.equal(body.towns.length, 0);
    assert.ok(body.source.message);
  } finally {
    await new Promise((r) => app.server.close(r));
  }
});
