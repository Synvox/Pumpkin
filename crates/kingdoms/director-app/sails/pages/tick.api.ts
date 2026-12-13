---
methods: [GET, POST]
security: definer
---
/**
 * Cron tick: poll /war and /kingdoms, then POST /attacks and /chat.
 * Secrets stay server-side. No hardcoded warmup probe of 0,0: if /war is
 * empty the loop waits, same as the Node director.
 */
const base = String(process.env.KINGDOMS_SERVER_URL || "").replace(/\/+$/, "");
const token = String(process.env.KINGDOMS_HTTP_TOKEN || "");

function writeJson(path: string, value: object) {
  fs.mkdirSync("data", { recursive: true });
  fs.writeFileSync(path, JSON.stringify(value));
}

if (!base || !token) {
  respond(500, "KINGDOMS_SERVER_URL and KINGDOMS_HTTP_TOKEN are required");
} else {
  const headers = {
    authorization: `Bearer ${token}`,
    accept: "application/json",
    "content-type": "application/json",
  };

  async function getJson(path: string) {
    const res = await fetch(`${base}${path}`, { headers });
    if (res.status === 429) {
      return { status: 429, json: {} };
    }
    const json = await res.json().catch(() => ({}));
    return { status: res.status, json };
  }

  async function postJson(path: string, body: object) {
    const res = await fetch(`${base}${path}`, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
    });
    const text = await res.text();
    return { status: res.status, text };
  }

  const war = await getJson("/war");
  if (war.status === 429) {
    respond(200, JSON.stringify({ ok: true, deferred: "429" }), "application/json");
  } else if (war.status !== 200) {
    writeJson("data/meta.json", {
      updatedAt: 0,
      error: `GET /war ${war.status}`,
      at: Date.now(),
    });
    respond(200, JSON.stringify({ ok: true, waiting: "GET /war failed" }), "application/json");
  } else {
    const towns = Array.isArray(war.json?.towns) ? war.json.towns : [];
    const kingdoms = await getJson("/kingdoms");
    writeJson("data/war.json", war.json || {});
    if (kingdoms.status === 200) {
      writeJson("data/kingdoms.json", kingdoms.json || {});
    }
    writeJson("data/meta.json", {
      updatedAt: Date.now(),
      error: null,
      tick: war.json?.tick || 0,
    });
    const launched: object[] = [];
    if (towns.length === 0) {
      const rec = {
        at: new Date().toISOString(),
        kind: "warmup",
        reason: "GET /war has no towns yet; waiting for plan cache",
      };
      fs.mkdirSync("data", { recursive: true });
      fs.appendFileSync("data/decisions.jsonl", `${JSON.stringify(rec)}\n`);
      respond(200, JSON.stringify({ ok: true, waiting: rec.reason, launched }), "application/json");
    } else {
      for (const kingdom of ["alder", "raven"]) {
        const busy = towns.some(
          (t: { raid_active?: boolean; raid_side?: string }) =>
            t.raid_active && String(t.raid_side || "").toLowerCase() === kingdom,
        );
        if (busy) {
          const rec = {
            at: new Date().toISOString(),
            kind: "skip",
            kingdom,
            reason: "already has an active raid",
          };
          fs.appendFileSync("data/decisions.jsonl", `${JSON.stringify(rec)}\n`);
          continue;
        }
        const rival = kingdom === "alder" ? "raven" : "alder";
        const candidates = towns
          .filter(
            (t: { id?: string; owner?: string; raid_active?: boolean }) =>
              t.id && !t.raid_active && String(t.owner || "").toLowerCase() !== kingdom,
          )
          .sort((a: { owner?: string; defenders?: number; id?: string }, b: { owner?: string; defenders?: number; id?: string }) => {
            const rank = (t: { owner?: string }) =>
              String(t.owner || "").toLowerCase() === rival ? 0 : String(t.owner || "") === "pillager" ? 1 : 2;
            const r = rank(a) - rank(b);
            if (r) return r;
            const g = Number(a.defenders || 0) - Number(b.defenders || 0);
            if (g) return g;
            return String(a.id).localeCompare(String(b.id));
          });
        const town = candidates[0];
        if (!town) continue;
        const garrison = Number(town.defenders || 0);
        const size = Math.max(16, Math.min(80, Math.ceil(garrison * 1.25) + 8));
        const reasons = [
          `quiet (raid_active=false)`,
          `enemy-held by ${String(town.owner || "unknown").toLowerCase()}`,
          `garrison ${garrison}`,
        ];
        const rec = {
          at: new Date().toISOString(),
          kind: "decision",
          kingdom,
          town: town.id,
          size,
          reasons,
          explain: `${kingdom} marches on ${town.id} (${reasons.join("; ")})`,
        };
        fs.appendFileSync("data/decisions.jsonl", `${JSON.stringify(rec)}\n`);
        const attack = await postJson("/attacks", { kingdom, town: town.id, size });
        launched.push({ kingdom, town: town.id, size, status: attack.status });
        fs.appendFileSync(
          "data/decisions.jsonl",
          `${JSON.stringify({ at: new Date().toISOString(), kind: "attack", kingdom, town: town.id, status: attack.status })}\n`,
        );
        if (attack.status >= 200 && attack.status < 300) {
          const name = kingdom === "alder" ? "Sir Aldric" : "Lady Corvina";
          await postJson("/chat", {
            name,
            message: `${kingdom} marches on ${town.id} with ${size}.`,
          });
        }
      }
      respond(200, JSON.stringify({ ok: true, launched }), "application/json");
    }
  }
}
