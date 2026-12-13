---
methods: [GET]
---
/**
 * Public read-only war map. Secrets never leave the tick handler.
 * Built from the last verified /war poll, /kingdoms, webhook events, and
 * the director decision log. Stale or missing reports are labelled as such.
 */
const STALE_MS = 15_000;
const TIMELINE = ["raid_started", "gate_breached", "town_captured", "capital_captured"];

function readJson(path: string, fallback: object) {
  try {
    return JSON.parse(fs.readFileSync(path, "utf8"));
  } catch {
    return fallback;
  }
}

function readLines(path: string): object[] {
  try {
    return fs
      .readFileSync(path, "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line: string) => {
        try {
          return JSON.parse(line);
        } catch {
          return null;
        }
      })
      .filter(Boolean);
  } catch {
    return [];
  }
}

const DEFAULT_HOLD_TICKS = 200;

function captureBarWidth(hold: number, ticks: number) {
  if (!Number.isFinite(hold) || hold <= 0 || !Number.isFinite(ticks) || ticks <= 0) return 0;
  return Math.min(1, Math.max(0, hold / ticks));
}

function holdTicksOf(row: { hold_ticks?: number; occupy_ticks?: number }, war: { hold_ticks?: number; occupy_ticks?: number }) {
  for (const c of [row.hold_ticks, row.occupy_ticks, war.hold_ticks, war.occupy_ticks]) {
    const n = Number(c);
    if (Number.isFinite(n) && n > 0) return n;
  }
  return DEFAULT_HOLD_TICKS;
}

function finiteCount(...candidates: unknown[]) {
  for (const c of candidates) {
    const n = Number(c);
    if (Number.isFinite(n) && n > 0) return n;
  }
  for (const c of candidates) {
    const n = Number(c);
    if (Number.isFinite(n)) return n;
  }
  return 0;
}

function xz(point: { x?: number; z?: number } | null | undefined) {
  if (!point) return null;
  const x = Number(point.x);
  const z = Number(point.z);
  if (!Number.isFinite(x) || !Number.isFinite(z)) return null;
  return { x, z };
}

function isCapital(id: string) {
  const t = String(id || "").trim();
  if (t === "0,0" || t === "0:0") return true;
  const parts = t.split(":");
  return parts.length >= 3 && parts[1] === "0" && parts[2] === "0";
}

function townIdFromNote(note: string) {
  const m = String(note || "").match(/(\d+:-?\d+:-?\d+)|(-?\d+,-?\d+)/);
  return m ? m[0] : "";
}

const war = readJson("data/war.json", { tick: 0, towns: [], scores: {} }) as {
  tick?: number;
  scores?: object;
  towns?: object[];
  hold_ticks?: number;
  occupy_ticks?: number;
};
const kingdomsDoc = readJson("data/kingdoms.json", { kingdoms: [] }) as { kingdoms?: object[] };
const meta = readJson("data/meta.json", { updatedAt: 0, error: null }) as {
  updatedAt?: number;
  error?: string | null;
};
const events = readLines("data/events.jsonl");
const decisionLines = readLines("data/decisions.jsonl");
const now = Date.now();
const updatedAt = Number(meta.updatedAt) || 0;
const error = meta.error ? String(meta.error) : null;
let source: { state: string; asOf: number | null; asOfIso: string | null; message: string };
if (!updatedAt) {
  source = {
    state: "unreachable",
    asOf: null,
    asOfIso: null,
    message: error
      ? `The scouts cannot reach the realm (${error}).`
      : "The scouts have not yet returned. No war report is on the table.",
  };
} else if (now - updatedAt > STALE_MS) {
  const asOfIso = new Date(updatedAt).toISOString();
  source = error
    ? {
        state: "unreachable",
        asOf: updatedAt,
        asOfIso,
        message: `The last true report is from ${asOfIso}. The courier is lost (${error}).`,
      }
    : {
        state: "stale",
        asOf: updatedAt,
        asOfIso,
        message: `The map is stale. Last true report ${asOfIso}.`,
      };
} else {
  const asOfIso = new Date(updatedAt).toISOString();
  source = {
    state: "live",
    asOf: updatedAt,
    asOfIso,
    message: `Last true report ${asOfIso}.`,
  };
}

const townsIn = Array.isArray(war.towns) ? war.towns : [];
const towns = townsIn
  .map((raw) => {
    const t = raw as {
      id?: string;
      kingdom?: string;
      owner?: string;
      alarm?: boolean;
      keep?: { x: number; z: number };
      flag?: { x: number; z: number };
      gate?: { x: number; z: number };
      gates?: { kind?: string; x: number; z: number }[];
      defenders?: number;
      defenders_alive?: number;
      garrison?: number;
      occupy_hold?: number;
      occupy_need?: number;
      hold_ticks?: number;
      occupy_ticks?: number;
      retake_hold?: number;
      flag_status?: string;
      raid_active?: boolean;
      live?: boolean;
    };
    const id = String(t.id || "").trim();
    const keep = xz(t.keep);
    if (!id || !keep) return null;
    const gates = (Array.isArray(t.gates) ? t.gates : [])
      .map((g) => {
        const p = xz(g);
        return p ? { kind: String(g.kind || "town"), ...p } : null;
      })
      .filter(Boolean);
    if (gates.length === 0) {
      const g = xz(t.gate);
      if (g) gates.push({ kind: "town", ...g });
    }
    return {
      id,
      kingdom: String(t.kingdom || t.owner || "").toLowerCase(),
      owner: String(t.owner || t.kingdom || "").toLowerCase(),
      alarm: t.alarm === true,
      keep,
      gates,
      flag: xz(t.flag) || keep,
      garrison: finiteCount(t.garrison, t.defenders, t.defenders_alive),
      defendersAlive:
        t.defenders_alive != null && Number.isFinite(Number(t.defenders_alive))
          ? Number(t.defenders_alive)
          : t.live === true
            ? Number(t.defenders ?? 0) || 0
            : null,
      occupyHold: Number(t.occupy_hold ?? 0) || 0,
      occupyNeed: Number(t.occupy_need ?? 0) || 0,
      holdTicks: holdTicksOf(t, war as { hold_ticks?: number; occupy_ticks?: number }),
      retakeHold: Number(t.retake_hold ?? 0) || 0,
      capturePct: captureBarWidth(
        (Number(t.occupy_hold ?? 0) || 0) > 0
          ? Number(t.occupy_hold ?? 0) || 0
          : Number(t.retake_hold ?? 0) || 0,
        holdTicksOf(t, war as { hold_ticks?: number; occupy_ticks?: number }),
      ),
      barWidth: captureBarWidth(
        (Number(t.occupy_hold ?? 0) || 0) > 0
          ? Number(t.occupy_hold ?? 0) || 0
          : Number(t.retake_hold ?? 0) || 0,
        holdTicksOf(t, war as { hold_ticks?: number; occupy_ticks?: number }),
      ),
      captureCaption: (() => {
        const occupyHold = Number(t.occupy_hold ?? 0) || 0;
        const retakeHold = Number(t.retake_hold ?? 0) || 0;
        const hold = occupyHold > 0 ? occupyHold : retakeHold;
        if (hold <= 0) return null;
        const ticks = holdTicksOf(t, war as { hold_ticks?: number; occupy_ticks?: number });
        const pct = Math.round(captureBarWidth(hold, ticks) * 100);
        const need = Number(t.occupy_need ?? 0) || 3;
        const verb =
          t.flag_status === "reclaiming" || (retakeHold > 0 && occupyHold <= 0)
            ? "reclaiming"
            : "capturing";
        return `${verb} ${pct}% · needs ${need} on the plate`;
      })(),
      flagStatus: String(t.flag_status || "idle"),
      raidActive: t.raid_active === true,
      live: t.live === true,
      capital: isCapital(id),
    };
  })
  .filter(Boolean);

const raids = townsIn
  .map((raw) => {
    const t = raw as {
      id?: string;
      raid_active?: boolean;
      camp?: { x: number; z: number };
      column?: { x: number; z: number };
      gate?: { x: number; z: number };
      flag?: { x: number; z: number };
      keep?: { x: number; z: number };
      raiders?: number;
      army?: number;
      defenders?: number;
      defenders_alive?: number;
      garrison?: number;
      mustering?: boolean;
      raiders_killed?: number;
      defenders_killed?: number;
      gate_breached?: boolean;
      raid_side?: string;
      live?: boolean;
      occupy_hold?: number;
      occupy_need?: number;
    };
    if (t.raid_active !== true) return null;
    return {
      town: String(t.id || ""),
      camp: xz(t.camp),
      column: xz(t.column),
      target: xz(t.gate) || xz(t.flag) || xz(t.keep),
      army: finiteCount(t.army, t.live ? 0 : t.raiders),
      raiders: Number(t.raiders ?? 0) || 0,
      defenders: finiteCount(t.garrison, t.defenders),
      defendersAlive: Number.isFinite(Number(t.defenders_alive))
        ? Number(t.defenders_alive)
        : t.live
          ? Number(t.defenders ?? 0) || 0
          : 0,
      mustering:
        t.mustering === true || t.live !== true || (Number(t.raiders) || 0) === 0,
      raidersKilled: Number(t.raiders_killed ?? 0) || 0,
      defendersKilled: Number(t.defenders_killed ?? 0) || 0,
      gateBreached: t.gate_breached === true,
      raidSide: String(t.raid_side || "").toLowerCase() || null,
      live: t.live === true,
      occupyHold: Number(t.occupy_hold ?? 0) || 0,
      occupyNeed: Number(t.occupy_need ?? 0) || 0,
    };
  })
  .filter(Boolean);

const timeline = events
  .map((ev) => {
    const e = ev as {
      event?: string;
      town?: string;
      note?: string;
      tick?: number;
      at?: string;
      ts?: number;
      x?: number;
      z?: number;
      actor?: unknown;
      other?: unknown;
    };
    const name = String(e.event || "");
    const town = String(e.town || townIdFromNote(e.note || ""));
    const kind =
      name === "town_captured" && (isCapital(town) || /capital/i.test(String(e.note || "")))
        ? "capital_captured"
        : name;
    if (!TIMELINE.includes(kind)) return null;
    return {
      event: kind,
      tick: Number.isFinite(Number(e.tick)) ? Number(e.tick) : null,
      at: e.at || null,
      ts: Number.isFinite(Number(e.ts)) ? Number(e.ts) : null,
      town,
      x: Number.isFinite(Number(e.x)) ? Number(e.x) : null,
      z: Number.isFinite(Number(e.z)) ? Number(e.z) : null,
      note: e.note ? String(e.note) : null,
      actor: e.actor ?? null,
      other: e.other ?? null,
    };
  })
  .filter(Boolean)
  .slice(-64);

const mappedDecisions = decisionLines
  .filter((d) => {
    const kind = String((d as { kind?: string }).kind || "");
    return kind === "decision" || kind === "attack" || kind === "skip" || kind === "warmup";
  })
  .map((d) => {
    const row = d as {
      at?: string;
      kind?: string;
      kingdom?: string;
      town?: string;
      size?: number;
      status?: number;
      reasons?: string[];
      explain?: string;
      reason?: string;
    };
    return {
      at: row.at || null,
      kind: row.kind,
      kingdom: row.kingdom || null,
      town: row.town || null,
      size: row.size ?? null,
      status: row.status ?? null,
      reasons: Array.isArray(row.reasons) ? row.reasons : [],
      explain: row.explain || row.reason || null,
      repeat: undefined as number | undefined,
    };
  });
const collapsedDecisions: typeof mappedDecisions = [];
for (const d of mappedDecisions) {
  const last = collapsedDecisions[collapsedDecisions.length - 1];
  if (
    d.kind === "skip" &&
    last &&
    last.kind === "skip" &&
    last.explain === d.explain &&
    last.kingdom === d.kingdom
  ) {
    last.repeat = (last.repeat || 1) + 1;
    last.at = d.at;
    continue;
  }
  collapsedDecisions.push({ ...d, repeat: d.kind === "skip" ? 1 : undefined });
}
const meaningful = collapsedDecisions.filter((d) => d.kind === "decision" || d.kind === "attack");
const keep = new Set<(typeof collapsedDecisions)[number]>();
for (const d of meaningful.slice(-8)) keep.add(d);
for (const d of collapsedDecisions.slice(-6)) keep.add(d);
const decisions = collapsedDecisions.filter((d) => keep.has(d)).slice(-12);

const kingdomRows = Array.isArray(kingdomsDoc.kingdoms) ? kingdomsDoc.kingdoms : [];
const payload = {
  source,
  tick: Number(war.tick) || 0,
  scores: { alder: 0, raven: 0, pillager: 0, ...(war.scores || {}) },
  kingdoms: kingdomRows.map((k) => {
    const row = k as { id?: string; score?: number; towns?: number; garrison?: number };
    return {
      id: String(row.id || "").toLowerCase(),
      score: Number(row.score) || 0,
      towns: Number(row.towns) || 0,
      garrison: Number(row.garrison) || 0,
    };
  }),
  towns,
  raids,
  timeline,
  decisions,
};

respond(200, JSON.stringify(payload), "application/json");
