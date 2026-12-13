/**
 * Public war-map view-model. Built only from GET /war, GET /kingdoms,
 * verified webhooks, and the director decision trace. Nothing is invented:
 * a missing column stays null; an unreachable server is labelled as such.
 */

import { captureFields } from "./map-layout.js";

export const MAP_STALE_MS = 15_000;
export {
  captureBarWidth,
  captureCaption,
  boundsOf,
  layoutMap,
  placeLabels,
  markerBoxes,
  labelBox,
  boxesOverlap,
  DEFAULT_HOLD_TICKS,
} from "./map-layout.js";

export const TIMELINE_EVENTS = [
  "raid_started",
  "gate_breached",
  "town_captured",
  "capital_captured",
];

const KINGDOMS = ["alder", "raven", "pillager"];

function asArray(v) {
  return Array.isArray(v) ? v : [];
}

function asObj(v) {
  return v && typeof v === "object" && !Array.isArray(v) ? v : {};
}

function xz(point) {
  if (!point || typeof point !== "object") {
    return null;
  }
  const x = Number(point.x);
  const z = Number(point.z);
  if (!Number.isFinite(x) || !Number.isFinite(z)) {
    return null;
  }
  return { x, z };
}

function isCapital(id) {
  const t = String(id || "").trim();
  if (t === "0,0" || t === "0:0") {
    return true;
  }
  const parts = t.split(":");
  return parts.length >= 3 && parts[1] === "0" && parts[2] === "0";
}

function townIdFromNote(note) {
  const s = String(note || "");
  const m = s.match(/(\d+:-?\d+:-?\d+)|(-?\d+,-?\d+)/);
  return m ? m[0] : "";
}

function eventName(ev) {
  return String(ev?.event || "").trim();
}

function capitalCaptured(ev) {
  if (eventName(ev) !== "town_captured") {
    return false;
  }
  const id = String(ev.town || townIdFromNote(ev.note) || "");
  return isCapital(id) || /capital/i.test(String(ev.note || ""));
}

function sourceOf({ updatedAt, now, error, staleMs }) {
  const limit = staleMs ?? MAP_STALE_MS;
  const nowMs = Number.isFinite(now) ? now : Date.now();
  if (!updatedAt) {
    return {
      state: "unreachable",
      asOf: null,
      asOfIso: null,
      message: error
        ? `The scouts cannot reach the realm (${error}).`
        : "The scouts have not yet returned. No war report is on the table.",
    };
  }
  const age = nowMs - updatedAt;
  const asOfIso = new Date(updatedAt).toISOString();
  if (error && age > limit) {
    return {
      state: "unreachable",
      asOf: updatedAt,
      asOfIso,
      message: `The last true report is from ${asOfIso}. The courier is lost (${error}).`,
    };
  }
  if (age > limit) {
    return {
      state: "stale",
      asOf: updatedAt,
      asOfIso,
      message: `The map is stale. Last true report ${asOfIso}.`,
    };
  }
  return {
    state: "live",
    asOf: updatedAt,
    asOfIso,
    message: `Last true report ${asOfIso}.`,
  };
}

function finiteCount(...candidates) {
  for (const c of candidates) {
    const n = Number(c);
    if (Number.isFinite(n) && n > 0) {
      return n;
    }
  }
  for (const c of candidates) {
    const n = Number(c);
    if (Number.isFinite(n)) {
      return n;
    }
  }
  return 0;
}

function townGarrison(t) {
  return finiteCount(t.garrison, t.defenders, t.defenders_alive);
}

function defendersAliveOf(t) {
  if (t.defenders_alive != null && Number.isFinite(Number(t.defenders_alive))) {
    return Number(t.defenders_alive);
  }
  if (t.live === true && t.garrison == null && t.defenders != null) {
    return Number(t.defenders) || 0;
  }
  return t.live === true ? 0 : null;
}

function townView(t, war) {
  const id = String(t?.id || "").trim();
  const keep = xz(t.keep);
  const flag = xz(t.flag) || keep;
  const gates = asArray(t.gates)
    .map((g) => {
      const p = xz(g);
      if (!p) {
        return null;
      }
      return { kind: String(g.kind || "town"), ...p };
    })
    .filter(Boolean);
  if (gates.length === 0) {
    const g = xz(t.gate);
    if (g) {
      gates.push({ kind: "town", ...g });
    }
  }
  const raidActive = t.raid_active === true;
  const live = t.live === true;
  const garrison = townGarrison(t);
  const defendersAlive = defendersAliveOf(t);
  const cap = captureFields(t, war);
  const bits = [id, String(t.owner || t.kingdom || "").toLowerCase(), `garrison ${garrison}`];
  if (raidActive && defendersAlive != null) {
    bits.push(`defenders alive ${defendersAlive}`);
  }
  if (t.alarm === true || t._alarmHook === true) {
    bits.push("ALARM");
  }
  if (cap.captureCaption) {
    bits.push(cap.captureCaption);
  }
  return {
    id,
    kingdom: String(t.kingdom || t.owner || "").toLowerCase(),
    owner: String(t.owner || t.kingdom || "").toLowerCase(),
    alarm: t.alarm === true || t._alarmHook === true,
    keep,
    gates,
    flag,
    garrison,
    defendersAlive,
    occupyHold: cap.occupyHold,
    occupyNeed: cap.occupyNeed,
    holdTicks: cap.holdTicks,
    retakeHold: cap.retakeHold,
    capturePct: cap.capturePct,
    barWidth: cap.barWidth,
    captureCaption: cap.captureCaption,
    caption: bits.join(" · "),
    flagStatus: cap.flagStatus,
    raidActive,
    live,
    capital: isCapital(id),
  };
}

function raidView(t, war) {
  if (!t || t.raid_active !== true) {
    return null;
  }
  const camp = xz(t.camp);
  const column = xz(t.column);
  const target = xz(t.gate) || xz(t.flag) || xz(t.keep);
  const live = t.live === true;
  const army = finiteCount(t.army, live ? 0 : t.raiders);
  const raiders = Number.isFinite(Number(t.raiders)) ? Number(t.raiders) : 0;
  const defendersAlive = defendersAliveOf(t);
  const defCount = defendersAlive ?? finiteCount(t.defenders);
  const mustering =
    t.mustering === true || !live || raiders === 0;
  const cap = captureFields(t, war);
  const side = String(t.raid_side || "").toLowerCase();
  const caption = mustering
    ? `camp ${side} mustering${army > 0 ? ` · host ${army}` : ""}`.trim()
    : `camp ${side} ${raiders} vs ${defCount}`.trim();
  return {
    town: String(t.id || ""),
    camp,
    column,
    target,
    army,
    raiders,
    defenders: finiteCount(t.garrison, t.defenders),
    defendersAlive: defCount,
    raidersKilled: Number(t.raiders_killed ?? 0) || 0,
    defendersKilled: Number(t.defenders_killed ?? 0) || 0,
    gateBreached: t.gate_breached === true,
    raidSide: side || null,
    live,
    mustering,
    occupyHold: cap.occupyHold,
    occupyNeed: cap.occupyNeed,
    holdTicks: cap.holdTicks,
    retakeHold: cap.retakeHold,
    capturePct: cap.capturePct,
    barWidth: cap.barWidth,
    captureCaption: cap.captureCaption,
    caption,
    columnCaption: `column kills ${Number(t.defenders_killed ?? 0) || 0}/${Number(t.raiders_killed ?? 0) || 0}${t.gate_breached === true ? " · gate down" : ""}`,
  };
}

function timelineFrom(events) {
  const rows = [];
  for (const ev of asArray(events)) {
    const name = eventName(ev);
    if (!TIMELINE_EVENTS.includes(name) && name !== "town_captured") {
      continue;
    }
    const town = String(ev.town || townIdFromNote(ev.note) || "");
    const kind = capitalCaptured(ev) ? "capital_captured" : name;
    if (!TIMELINE_EVENTS.includes(kind)) {
      continue;
    }
    rows.push({
      event: kind,
      tick: Number.isFinite(Number(ev.tick)) ? Number(ev.tick) : null,
      at: ev.at || null,
      ts: Number.isFinite(Number(ev.ts)) ? Number(ev.ts) : null,
      town,
      x: Number.isFinite(Number(ev.x)) ? Number(ev.x) : null,
      z: Number.isFinite(Number(ev.z)) ? Number(ev.z) : null,
      note: ev.note ? String(ev.note) : null,
      actor: ev.actor ?? null,
      other: ev.other ?? null,
    });
  }
  return rows.slice(-64);
}

function decisionsFrom(entries) {
  const mapped = asArray(entries)
    .map((d) => {
      if (typeof d === "string") {
        try {
          return JSON.parse(d);
        } catch {
          return null;
        }
      }
      return d && typeof d === "object" ? d : null;
    })
    .filter(
      (d) =>
        d &&
        (d.kind === "decision" ||
          d.kind === "attack" ||
          d.kind === "skip" ||
          d.kind === "warmup"),
    )
    .map((d) => ({
      at: d.at || null,
      kind: d.kind,
      kingdom: d.kingdom || null,
      town: d.town || null,
      size: d.size ?? null,
      status: d.status ?? null,
      reasons: asArray(d.reasons),
      explain: d.explain || d.reason || null,
    }));
  const collapsed = [];
  const skipByKey = new Map();
  for (const d of mapped) {
    if (d.kind === "skip") {
      const key = `${d.kingdom || ""}|${d.explain}`;
      const prev = skipByKey.get(key);
      if (prev) {
        prev.repeat = (prev.repeat || 1) + 1;
        prev.at = d.at;
        continue;
      }
      const row = { ...d, repeat: 1 };
      skipByKey.set(key, row);
      collapsed.push(row);
      continue;
    }
    collapsed.push({ ...d, repeat: undefined });
  }
  const meaningful = collapsed.filter(
    (d) => d.kind === "decision" || d.kind === "attack",
  );
  const skips = collapsed.filter((d) => d.kind === "skip").slice(-2);
  const keep = new Set([...meaningful.slice(-8), ...skips]);
  return collapsed.filter((d) => keep.has(d)).slice(-12);
}

function scoresFrom(war, kingdoms) {
  const scores = { alder: 0, raven: 0, pillager: 0, ...asObj(war.scores) };
  for (const row of asArray(kingdoms)) {
    const id = String(row.id || "").toLowerCase();
    if (KINGDOMS.includes(id) && Number.isFinite(Number(row.score))) {
      scores[id] = Number(row.score);
    }
  }
  return scores;
}

/**
 * @param {{
 *   war?: object,
 *   kingdoms?: object[] | { kingdoms: object[] },
 *   events?: object[],
 *   decisions?: object[] | string[],
 *   updatedAt?: number | null,
 *   now?: number,
 *   error?: string | null,
 *   staleMs?: number,
 * }} input
 */
export function buildMapView(input = {}) {
  const war = asObj(input.war);
  const kingdomRows = Array.isArray(input.kingdoms)
    ? input.kingdoms
    : asArray(input.kingdoms?.kingdoms);
  const townsIn = asArray(war.towns);
  const nowMs = Number.isFinite(input.now) ? input.now : Date.now();
  const alarmed = new Set();
  for (const ev of asArray(input.events)) {
    if (eventName(ev) !== "town_alarm") {
      continue;
    }
    const tsMs = Number.isFinite(Number(ev.ts))
      ? Number(ev.ts) * 1000
      : Date.parse(ev.at || "") || 0;
    if (tsMs && nowMs - tsMs > 20_000) {
      continue;
    }
    const id = String(ev.town || townIdFromNote(ev.note) || "");
    if (id) {
      alarmed.add(id);
    }
  }
  const towns = townsIn
    .map((t) =>
      townView(
        alarmed.has(String(t?.id || "")) ? { ...t, _alarmHook: true } : t,
        war,
      ),
    )
    .filter((t) => t.id && t.keep);
  const raids = townsIn.map((t) => raidView(t, war)).filter(Boolean);
  const source = sourceOf({
    updatedAt: input.updatedAt || 0,
    now: input.now,
    error: input.error,
    staleMs: input.staleMs,
  });
  return {
    source,
    tick: Number(war.tick) || 0,
    scores: scoresFrom(war, kingdomRows),
    kingdoms: kingdomRows.map((k) => ({
      id: String(k.id || "").toLowerCase(),
      score: Number(k.score) || 0,
      towns: Number(k.towns) || 0,
      garrison: Number(k.garrison) || 0,
    })),
    towns,
    raids,
    timeline: timelineFrom(input.events),
    decisions: decisionsFrom(input.decisions),
  };
}

/** Strip anything that could leak a token or webhook secret. */
export function publicMapPayload(view) {
  const json = JSON.stringify(view);
  if (/KINGDOMS_HTTP_TOKEN|KINGDOMS_HTTP_WEBHOOK|Bearer /i.test(json)) {
    return {
      source: {
        state: "unreachable",
        asOf: null,
        asOfIso: null,
        message: "The chronicle refused to copy a sealed letter.",
      },
      tick: 0,
      scores: { alder: 0, raven: 0, pillager: 0 },
      kingdoms: [],
      towns: [],
      raids: [],
      timeline: [],
      decisions: [],
    };
  }
  return view;
}
