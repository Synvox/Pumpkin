/** Honour 429 Retry-After and exponential backoff. Never busy-loops. */

export const INITIAL_MS = 200;
export const MAX_MS = 8_000;
export const MULTIPLIER = 2;

function parseRetryAfter(header, nowMs) {
  if (header == null || header === "") {
    return null;
  }
  const raw = String(header).trim();
  const secs = Number(raw);
  if (Number.isFinite(secs) && secs >= 0) {
    return Math.min(secs * 1000, MAX_MS);
  }
  const when = Date.parse(raw);
  if (Number.isFinite(when)) {
    return Math.max(0, Math.min(when - nowMs, MAX_MS));
  }
  return null;
}

export class Backoff {
  /**
   * @param {{ initialMs?: number, maxMs?: number, random?: () => number }} [opts]
   */
  constructor(opts = {}) {
    this.initialMs = opts.initialMs ?? INITIAL_MS;
    this.maxMs = opts.maxMs ?? MAX_MS;
    this.random = opts.random ?? (() => 0);
    this.failures = 0;
    this.nextDelayMs = 0;
  }

  reset() {
    this.failures = 0;
    this.nextDelayMs = 0;
  }

  /**
   * @param {number} status HTTP status, or 0 for a transport error
   * @param {string | null} [retryAfter]
   * @param {number} [nowMs]
   */
  record(status, retryAfter = null, nowMs = Date.now()) {
    const retryable = status === 0 || status === 429 || (status >= 500 && status < 600);
    if (!retryable) {
      if (status >= 200 && status < 300) {
        this.reset();
      }
      this.nextDelayMs = 0;
      return this.nextDelayMs;
    }
    this.failures += 1;
    const hinted = status === 429 ? parseRetryAfter(retryAfter, nowMs) : null;
    const exp = Math.min(
      this.maxMs,
      this.initialMs * MULTIPLIER ** (this.failures - 1),
    );
    const jitter = Math.floor(exp * 0.1 * this.random());
    this.nextDelayMs = hinted ?? exp + jitter;
    return this.nextDelayMs;
  }

  get delayMs() {
    return this.nextDelayMs;
  }

  shouldRetry(status) {
    return status === 0 || status === 429 || (status >= 500 && status < 600);
  }
}

/** Sleep helper used by the HTTP client. Tests inject `sleep`. */
export function wait(ms, sleep = (n) => new Promise((r) => setTimeout(r, n))) {
  if (ms <= 0) {
    return Promise.resolve();
  }
  return sleep(ms);
}
