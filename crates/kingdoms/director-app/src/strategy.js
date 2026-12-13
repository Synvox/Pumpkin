/**
 * Deterministic, explainable war director. No randomness: given the same
 * /war snapshot, the same kingdom always picks the same town and size.
 */

export const MIN_ARMY = 16;
export const MAX_ARMY = 80;
export const KINGDOMS = ["alder", "raven"];

function clamp(n, lo, hi) {
  return Math.max(lo, Math.min(hi, n));
}

function asTowns(war) {
  const towns = war?.towns;
  return Array.isArray(towns) ? towns : [];
}

function townId(t) {
  return String(t?.id ?? "").trim();
}

function ownerOf(t) {
  return String(t?.owner ?? t?.kingdom ?? "").trim().toLowerCase();
}

function garrisonOf(t) {
  const n = Number(t?.defenders ?? t?.defenders_alive ?? 0);
  return Number.isFinite(n) ? n : 0;
}

function raidActive(t) {
  return t?.raid_active === true;
}

function raidSide(t) {
  return String(t?.raid_side ?? "").trim().toLowerCase();
}

function isCapital(id) {
  const t = String(id).trim();
  if (t === "0,0" || t === "0:0") {
    return true;
  }
  const parts = t.split(":");
  return parts.length >= 3 && parts[1] === "0" && parts[2] === "0";
}

/** Rival for alder/raven. Pillager is never ordered to march. */
export function rivalOf(kingdom) {
  return kingdom === "alder" ? "raven" : "alder";
}

export function kingdomHasActiveRaid(kingdom, towns) {
  const k = kingdom.toLowerCase();
  return towns.some((t) => raidActive(t) && raidSide(t) === k);
}

/**
 * Quiet enemy town: not owned by `kingdom`, no raid running.
 * Prefers the rival kingdom's towns, then pillager, then anyone else.
 * Tie-break: lower garrison, then lexicographic id.
 */
export function pickTarget(kingdom, towns) {
  const k = kingdom.trim().toLowerCase();
  const rival = rivalOf(k);
  const candidates = towns.filter((t) => {
    const id = townId(t);
    if (!id) {
      return false;
    }
    if (raidActive(t)) {
      return false;
    }
    if (ownerOf(t) === k) {
      return false;
    }
    return true;
  });
  if (candidates.length === 0) {
    return null;
  }
  const rank = (t) => {
    const owner = ownerOf(t);
    if (owner === rival) {
      return 0;
    }
    if (owner === "pillager") {
      return 1;
    }
    return 2;
  };
  candidates.sort((a, b) => {
    const ra = rank(a);
    const rb = rank(b);
    if (ra !== rb) {
      return ra - rb;
    }
    const ga = garrisonOf(a);
    const gb = garrisonOf(b);
    if (ga !== gb) {
      return ga - gb;
    }
    return townId(a).localeCompare(townId(b));
  });
  return candidates[0];
}

/** Army size from garrison. Deterministic, stays well under the server's 400 cap. */
export function armySizeFor(town) {
  const garrison = garrisonOf(town);
  const need = Math.ceil(garrison * 1.25) + 8;
  return clamp(Math.max(MIN_ARMY, need), MIN_ARMY, MAX_ARMY);
}

export function reasonsFor(kingdom, town, towns) {
  const owner = ownerOf(town);
  const rival = rivalOf(kingdom);
  const garrison = garrisonOf(town);
  const reasons = [
    `quiet (raid_active=false)`,
    `enemy-held by ${owner || "unknown"}`,
    `garrison ${garrison}`,
    `army size ${armySizeFor(town)} = clamp(max(${MIN_ARMY}, ceil(garrison*1.25)+8), ${MIN_ARMY}, ${MAX_ARMY})`,
  ];
  if (owner === rival) {
    reasons.unshift(`prefer rival ${rival} over pillager/other`);
  } else if (owner === "pillager") {
    reasons.unshift("no rival town was quiet; falling back to pillager");
  }
  if (isCapital(townId(town))) {
    reasons.push("target is the capital");
  }
  const weaker = towns.filter(
    (t) =>
      townId(t) !== townId(town) &&
      !raidActive(t) &&
      ownerOf(t) !== kingdom &&
      garrisonOf(t) < garrison,
  );
  if (weaker.length === 0) {
    reasons.push("weakest eligible garrison (tie-break id)");
  }
  return reasons;
}

/**
 * One decision per marching kingdom. Skip a kingdom that already has a front.
 *
 * @returns {{ decisions: object[], skipped: object[] }}
 */
export function decideWar(war) {
  const towns = asTowns(war);
  const decisions = [];
  const skipped = [];
  for (const kingdom of KINGDOMS) {
    if (kingdomHasActiveRaid(kingdom, towns)) {
      skipped.push({
        kingdom,
        reason: "already has an active raid",
      });
      continue;
    }
    const town = pickTarget(kingdom, towns);
    if (!town) {
      skipped.push({ kingdom, reason: "no quiet enemy town" });
      continue;
    }
    const size = armySizeFor(town);
    const reasons = reasonsFor(kingdom, town, towns);
    decisions.push({
      kingdom,
      town: townId(town),
      size,
      defenders: garrisonOf(town),
      owner: ownerOf(town),
      reasons,
      explain: `${kingdom} marches on ${townId(town)} (${reasons.join("; ")})`,
    });
  }
  return { decisions, skipped };
}

export function heraldLine(decision) {
  const who = decision.kingdom === "alder" ? "Sir Aldric" : "Lady Corvina";
  return {
    name: who,
    message: `${decision.kingdom} marches on ${decision.town} with ${decision.size}.`,
  };
}

export function chatReply({ player, message, war }) {
  const { decisions } = decideWar(war || { towns: [] });
  const front = decisions[0];
  const said = String(message || "").trim().slice(0, 80);
  if (front) {
    return {
      name: "Marshal",
      message: `${player}, I heard you. ${front.kingdom} is bound for ${front.town}.`,
    };
  }
  if (said.toLowerCase().includes("attack") || said.toLowerCase().includes("war")) {
    return {
      name: "Marshal",
      message: `${player}, the fronts are quiet. Hold the walls.`,
    };
  }
  return {
    name: "Marshal",
    message: `${player}, the realm is watching. Stay with your banner.`,
  };
}
