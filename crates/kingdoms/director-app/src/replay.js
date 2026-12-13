/** Replay rejection: timestamp window plus event-id / nonce dedupe. */

export const DEFAULT_WINDOW_SECS = 300;
export const DEFAULT_CACHE_CAP = 4096;

export class ReplayGuard {
  /**
   * @param {{ windowSecs?: number, now?: () => number, cap?: number }} [opts]
   */
  constructor(opts = {}) {
    this.windowSecs = opts.windowSecs ?? DEFAULT_WINDOW_SECS;
    this.now = opts.now ?? (() => Math.floor(Date.now() / 1000));
    this.cap = opts.cap ?? DEFAULT_CACHE_CAP;
    this.seen = new Map();
  }

  prune(now) {
    const cutoff = now - this.windowSecs;
    for (const [id, ts] of this.seen) {
      if (ts < cutoff) {
        this.seen.delete(id);
      }
    }
    while (this.seen.size > this.cap) {
      const oldest = this.seen.keys().next().value;
      this.seen.delete(oldest);
    }
  }

  /**
   * @param {{ id?: string, ts?: number, nonce?: string }} event
   * @returns {{ ok: boolean, reason?: string }}
   */
  accept(event) {
    const now = this.now();
    this.prune(now);
    const ts = Number(event?.ts);
    if (!Number.isFinite(ts) || ts <= 0) {
      return { ok: false, reason: "missing ts" };
    }
    if (Math.abs(now - ts) > this.windowSecs) {
      return { ok: false, reason: "expired" };
    }
    const id = String(event?.id || event?.nonce || "").trim();
    if (!id) {
      return { ok: false, reason: "missing id" };
    }
    if (this.seen.has(id)) {
      return { ok: false, reason: "replay" };
    }
    this.seen.set(id, ts);
    return { ok: true };
  }
}
