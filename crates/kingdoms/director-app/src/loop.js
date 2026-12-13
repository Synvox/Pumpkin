import { ReplayGuard } from "./replay.js";
import { WarModel } from "./model.js";
import { ChatLimiter, composeReply } from "./chat.js";
import { decideWar, heraldLine } from "./strategy.js";
import { verifySignature } from "./hmac.js";
import { createLlm } from "./llm.js";
import { DecisionTrace } from "./trace.js";

function sameTownId(a, b) {
  const left = String(a || "").trim();
  const right = String(b || "").trim();
  if (!left || !right) {
    return false;
  }
  if (left === right) {
    return true;
  }
  const parts = (s) => {
    if (s.includes(":")) {
      const p = s.split(":");
      return p.length >= 3 ? `${p[1]},${p[2]}` : s;
    }
    return s.replace(":", ",");
  };
  return parts(left) === parts(right);
}

function parseJson(raw) {
  try {
    return JSON.parse(typeof raw === "string" ? raw : new TextDecoder().decode(raw));
  } catch {
    return null;
  }
}

export class Director {
  /**
   * @param {{ client: import('./client.js').KingdomsClient, secret: string, traffic?: object, llm?: object, trace?: DecisionTrace, replayWindowSecs?: number, chatPerPlayerMs?: number, now?: () => number }} opts
   */
  constructor(opts) {
    this.client = opts.client;
    this.secret = opts.secret;
    this.traffic = opts.traffic;
    this.model = new WarModel();
    this.replay = new ReplayGuard({
      windowSecs: opts.replayWindowSecs ?? 300,
      now: opts.nowSecs,
    });
    this.chat = new ChatLimiter({
      perPlayerMs: opts.chatPerPlayerMs,
      now: opts.nowMs,
    });
    this.llm = opts.llm || createLlm({ url: "" });
    this.trace = opts.trace || new DecisionTrace("");
    this.lastDecision = 0;
    this.busy = false;
    this.pending = false;
    this.launched = [];
    this.replies = [];
    this.cooldownUntil = { alder: 0, raven: 0 };
    this.blockedTowns = new Set();
    this._answered = new Set();
  }

  /**
   * Verify HMAC, reject replays, update the model. Returns immediately;
   * callers schedule {@link Director.tick} without blocking the HTTP handler.
   */
  async ingest(rawBody, signatureHeader) {
    this.traffic?.webhooks && (this.traffic.webhooks.received += 1);
    const ok = await verifySignature(this.secret, rawBody, signatureHeader);
    if (!ok) {
      this.traffic?.note("badSignature");
      return { status: 401, error: "bad signature" };
    }
    const event = parseJson(rawBody);
    if (!event || typeof event !== "object") {
      this.traffic?.note("other");
      return { status: 400, error: "invalid json" };
    }
    const gate = this.replay.accept(event);
    if (!gate.ok) {
      if (gate.reason === "replay") {
        this.traffic?.note("replay");
        // Idempotent ACK so the server's webhook worker does not retry.
        return { status: 200, event, duplicate: true };
      }
      if (gate.reason === "expired" || gate.reason === "missing ts") {
        this.traffic?.note("expired");
        return { status: 401, error: gate.reason };
      }
      this.traffic?.note("other");
      return { status: 400, error: gate.reason };
    }
    this.traffic?.note("accepted");
    this.model.applyEvent(event);
    return { status: 200, event };
  }

  async refresh() {
    const war = await this.client.get("/war");
    if (war.status === 200) {
      this.model.applyWar(war.json);
    } else {
      this.model.lastError = `GET /war ${war.status || "failed"}`;
    }
    const kingdoms = await this.client.get("/kingdoms");
    if (kingdoms.status === 200) {
      this.model.applyKingdoms(kingdoms.json);
    }
    return war;
  }

  async launch(decision) {
    this.trace.line({
      kind: "decision",
      kingdom: decision.kingdom,
      town: decision.town,
      size: decision.size,
      reasons: decision.reasons,
      explain: decision.explain,
    });
    const attack = await this.client.post("/attacks", {
      kingdom: decision.kingdom,
      town: decision.town,
      size: decision.size,
      defenders: Math.max(decision.size, decision.defenders || 0),
    });
    this.trace.line({
      kind: "attack",
      kingdom: decision.kingdom,
      town: decision.town,
      status: attack.status,
      body: attack.json,
      text: attack.text,
    });
    const running =
      attack.status === 409 && /already running/.test(String(attack.text || ""));
    if ((attack.status >= 200 && attack.status < 300) || running) {
      this.launched.push({ ...decision, id: attack.json?.id, at: Date.now() });
    }
    if (attack.status >= 200 && attack.status < 300) {
      const herald = heraldLine(decision);
      const chat = await this.client.post("/chat", herald);
      this.trace.line({
        kind: "herald",
        status: chat.status,
        ...herald,
      });
    }
    return attack;
  }

  async answerChat(player, message) {
    if (!this.chat.allow(player)) {
      this.trace.line({ kind: "chat-rate-limited", player });
      return null;
    }
    const reply = await composeReply({
      player,
      message,
      war: this.model.war,
      llm: this.llm,
    });
    const posted = await this.client.post("/chat", {
      name: reply.name,
      message: reply.message,
    });
    this.trace.line({
      kind: "chat-reply",
      player,
      status: posted.status,
      source: reply.source,
      message: reply.message,
    });
    if (posted.status >= 200 && posted.status < 300) {
      this.replies.push({ player, ...reply, at: Date.now() });
    }
    return posted;
  }

  isBlocked(town) {
    const id = String(town || "");
    if (this.blockedTowns.has(id)) {
      return true;
    }
    for (const blocked of this.blockedTowns) {
      if (sameTownId(id, blocked)) {
        return true;
      }
    }
    return false;
  }

  async tick() {
    if (this.busy) {
      this.pending = true;
      return { skipped: "busy" };
    }
    this.busy = true;
    try {
      await this.refresh();
      const pendingChat = this.model.events.filter((e) => e.event === "player_chat");
      for (const ev of pendingChat) {
        const key = `${ev.player}:${ev.id || ev.ts}`;
        if (this._answered.has(key)) {
          continue;
        }
        this._answered.add(key);
        await this.answerChat(ev.player || "traveller", ev.message || "");
      }
      let { decisions, skipped } = decideWar(this.model.war);
      const sides = String(process.env.KINGDOMS_DIRECTOR_SIDES || "alder,raven")
        .split(",")
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
      if (sides.length > 0) {
        decisions = decisions.filter((d) => sides.includes(d.kingdom));
      }
      if (decisions.length === 0 && (this.model.war.towns || []).length === 0) {
        this.trace.line({
          kind: "warmup",
          reason: "GET /war has no towns yet; waiting for plan cache",
        });
      }
      for (const skip of skipped) {
        this.trace.line({ kind: "skip", ...skip });
      }
      const results = [];
      const now = Date.now();
      for (const decision of decisions) {
        if (this.isBlocked(decision.town)) {
          this.trace.line({
            kind: "skip",
            kingdom: decision.kingdom,
            town: decision.town,
            reason: "town already resolved or held",
          });
          continue;
        }
        if ((this.cooldownUntil[decision.kingdom] || 0) > now) {
          this.trace.line({
            kind: "skip",
            kingdom: decision.kingdom,
            reason: "cooldown after last attack",
          });
          continue;
        }
        const posted = await this.launch(decision);
        results.push(posted);
        if (posted.status === 409) {
          await this.refresh();
          const text = String(posted.text || "");
          const towns = this.model.war.towns || [];
          const row = towns.find((t) => sameTownId(t.id, decision.town));
          const heldByUs =
            row && String(row.owner || "").toLowerCase() === decision.kingdom;
          if (/already held|already resolved/.test(text) || heldByUs) {
            this.blockedTowns.add(decision.town);
            this.cooldownUntil[decision.kingdom] = now + 60_000;
          } else if (/already running/.test(text)) {
            this.cooldownUntil[decision.kingdom] = now + 60_000;
          }
        } else if (posted.status === 200) {
          this.cooldownUntil[decision.kingdom] = now + 60_000;
        }
      }
      this.lastDecision = Date.now();
      return { decisions, skipped, results };
    } finally {
      this.busy = false;
      if (this.pending) {
        this.pending = false;
        setTimeout(() => {
          this.tick().catch(() => undefined);
        }, 0);
      }
    }
  }
}
