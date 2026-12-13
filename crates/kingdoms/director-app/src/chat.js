import { chatReply } from "./strategy.js";

export const DEFAULT_PER_PLAYER_MS = 15_000;
export const DEFAULT_GLOBAL_MS = 4_000;

export class ChatLimiter {
  /**
   * @param {{ perPlayerMs?: number, globalMs?: number, now?: () => number }} [opts]
   */
  constructor(opts = {}) {
    this.perPlayerMs = opts.perPlayerMs ?? DEFAULT_PER_PLAYER_MS;
    this.globalMs = opts.globalMs ?? DEFAULT_GLOBAL_MS;
    this.now = opts.now ?? (() => Date.now());
    this.lastByPlayer = new Map();
    this.lastGlobal = 0;
  }

  allow(player) {
    const now = this.now();
    const key = String(player || "").trim().toLowerCase() || "unknown";
    if (now - this.lastGlobal < this.globalMs) {
      return false;
    }
    const last = this.lastByPlayer.get(key) ?? 0;
    if (now - last < this.perPlayerMs) {
      return false;
    }
    this.lastByPlayer.set(key, now);
    this.lastGlobal = now;
    if (this.lastByPlayer.size > 256) {
      const oldest = this.lastByPlayer.keys().next().value;
      this.lastByPlayer.delete(oldest);
    }
    return true;
  }
}

/**
 * Build a herald reply. LLM output is used when it returns a safe string;
 * otherwise the deterministic marshal line.
 */
export async function composeReply({ player, message, war, llm }) {
  const fallback = chatReply({ player, message, war });
  if (llm?.enabled) {
    const generated = await llm.reply({ player, message, war });
    if (typeof generated === "string") {
      const text = generated.trim().replace(/[\x00-\x1f]/g, " ").slice(0, 256);
      if (text) {
        return { name: fallback.name, message: text, source: "llm" };
      }
    }
  }
  return { ...fallback, source: "template" };
}
