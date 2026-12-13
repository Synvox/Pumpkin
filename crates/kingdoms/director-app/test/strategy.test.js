import { test } from "node:test";
import assert from "node:assert/strict";
import {
  pickTarget,
  armySizeFor,
  decideWar,
  chatReply,
  rivalOf,
} from "../src/strategy.js";

const towns = [
  { id: "seed:0:0", owner: "alder", raid_active: false, defenders: 40 },
  { id: "seed:0:1", owner: "raven", raid_active: true, defenders: 8 },
  { id: "seed:1:0", owner: "raven", raid_active: false, defenders: 12 },
  { id: "seed:1:1", owner: "pillager", raid_active: false, defenders: 4 },
  { id: "seed:2:0", owner: "raven", raid_active: false, defenders: 6 },
];

test("pickTarget skips owned and busy towns, prefers the weaker rival", () => {
  const alder = pickTarget("alder", towns);
  assert.equal(alder.id, "seed:2:0");
  const raven = pickTarget("raven", towns);
  assert.equal(raven.id, "seed:0:0");
  assert.equal(pickTarget("alder", []), null);
});

test("same snapshot always yields the same decision", () => {
  const a = decideWar({ towns });
  const b = decideWar({ towns });
  assert.deepEqual(a, b);
  const alder = a.decisions.find((d) => d.kingdom === "alder");
  assert.equal(alder.town, "seed:2:0");
  assert.equal(alder.size, armySizeFor({ defenders: 6 }));
  assert.ok(alder.reasons.some((r) => r.includes("garrison 6")));
  assert.ok(alder.explain.includes("alder marches on seed:2:0"));
});

test("skips a kingdom that already has a front", () => {
  const fighting = [
    { id: "a", owner: "raven", raid_active: true, raid_side: "alder", defenders: 8 },
    { id: "b", owner: "alder", raid_active: false, defenders: 8 },
  ];
  const { decisions, skipped } = decideWar({ towns: fighting });
  assert.ok(skipped.some((s) => s.kingdom === "alder"));
  assert.ok(decisions.some((d) => d.kingdom === "raven"));
});

test("army size is clamped and grows with garrison", () => {
  assert.equal(armySizeFor({ defenders: 0 }), 16);
  assert.equal(armySizeFor({ defenders: 8 }), 18);
  assert.equal(armySizeFor({ defenders: 400 }), 80);
  assert.equal(rivalOf("alder"), "raven");
});

test("chat reply names the current front", () => {
  const reply = chatReply({
    player: "Ryan",
    message: "who is attacking?",
    war: { towns },
  });
  assert.equal(reply.name, "Marshal");
  assert.match(reply.message, /Ryan/);
  assert.match(reply.message, /alder is bound for seed:2:0/);
});
