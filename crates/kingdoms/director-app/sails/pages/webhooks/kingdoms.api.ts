---
methods: [POST]
security: definer
---
/**
 * Signed kingdoms webhook. Verify HMAC over the raw body, reject replays,
 * persist the event, return quickly. The cron tick posts actions.
 */
const secret = String(process.env.KINGDOMS_HTTP_WEBHOOK_SECRET || process.env.KINGDOMS_HTTP_TOKEN || "");
const raw = request.body || "";
const header = request.header("x-kingdoms-signature") || request.header("X-Kingdoms-Signature") || "";

async function hmacHex(key: string, body: string): Promise<string> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) {
    respond(500, "web crypto unavailable");
    return "";
  }
  const cryptoKey = await subtle.importKey(
    "raw",
    new TextEncoder().encode(key),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await subtle.sign("HMAC", cryptoKey, new TextEncoder().encode(body));
  return Array.from(new Uint8Array(sig), (b) => b.toString(16).padStart(2, "0")).join("");
}

function timingEqual(a: string, b: string): boolean {
  if (a.length !== b.length || a.length === 0) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

if (!secret) {
  respond(500, "director secret not configured");
} else {
  const got = String(header).trim().replace(/^sha256=/i, "").trim();
  const want = await hmacHex(secret, typeof raw === "string" ? raw : JSON.stringify(raw));
  if (!timingEqual(got, want)) {
    respond(401, "bad signature");
  } else {
    let event: { event?: string; id?: string; ts?: number } = {};
    try {
      event = typeof raw === "string" ? JSON.parse(raw) : raw;
    } catch {
      respond(400, "invalid json");
    }
    const now = Math.floor(Date.now() / 1000);
    const ts = Number(event.ts);
    if (!Number.isFinite(ts) || Math.abs(now - ts) > 300) {
      respond(401, "expired");
    } else if (!event.id) {
      respond(400, "missing id");
    } else {
      const seenPath = "data/seen-ids.json";
      let seen: Record<string, number> = {};
      try {
        seen = JSON.parse(fs.readFileSync(seenPath, "utf8"));
      } catch {
        seen = {};
      }
      if (seen[event.id]) {
        respond(200, JSON.stringify({ ok: true, duplicate: true }), "application/json");
      } else {
        seen[event.id] = ts;
        for (const [id, t] of Object.entries(seen)) {
          if (now - t > 300) delete seen[id];
        }
        fs.mkdirSync("data", { recursive: true });
        fs.writeFileSync(seenPath, JSON.stringify(seen));
        const eventsPath = "data/events.jsonl";
        fs.appendFileSync(eventsPath, `${typeof raw === "string" ? raw : JSON.stringify(raw)}\n`);
        respond(200, JSON.stringify({ ok: true, event: event.event }), "application/json");
      }
    }
  }
}
