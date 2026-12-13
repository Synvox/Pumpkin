---
methods: [GET, POST]
security: definer
---
/**
 * Cron tick: poll /war and /kingdoms, then POST /attacks and /chat.
 * Secrets stay server-side. Sails fetch needs the Cloudflare Tunnel on 443.
 */
const base = String(process.env.KINGDOMS_SERVER_URL || "").replace(/\/+$/, "");
const token = String(process.env.KINGDOMS_HTTP_TOKEN || "");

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
  } else {
    const towns = Array.isArray(war.json?.towns) ? war.json.towns : [];
    const launched: object[] = [];
    if (towns.length === 0) {
      const attack = await postJson("/attacks", { kingdom: "raven", town: "0,0", size: 24 });
      launched.push({
        kingdom: "raven",
        town: "0,0",
        size: 24,
        status: attack.status,
        warmup: true,
      });
    }
    for (const kingdom of ["alder", "raven"]) {
      const busy = towns.some(
        (t: { raid_active?: boolean; raid_side?: string }) =>
          t.raid_active && String(t.raid_side || "").toLowerCase() === kingdom,
      );
      if (busy) continue;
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
      const attack = await postJson("/attacks", { kingdom, town: town.id, size });
      launched.push({ kingdom, town: town.id, size, status: attack.status });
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
