import { Backoff, wait } from "./backoff.js";

const MAX_ATTEMPTS = 4;
/** Stay well under the server's 20 req/s cap. */
const MIN_GAP_MS = 80;

export class KingdomsClient {
  /**
   * @param {{ base: string, token: string, fetchImpl?: Function, sleep?: Function, traffic?: object, now?: () => number }} opts
   */
  constructor(opts) {
    this.base = String(opts.base || "").replace(/\/+$/, "");
    this.token = opts.token;
    this.fetchImpl = opts.fetchImpl || globalThis.fetch;
    this.sleep = opts.sleep || ((ms) => new Promise((r) => setTimeout(r, ms)));
    this.traffic = opts.traffic || null;
    this.now = opts.now || (() => Date.now());
    this.backoff = new Backoff();
    this.lastCall = 0;
    this.queue = Promise.resolve();
  }

  headers(extra = {}) {
    return {
      authorization: `Bearer ${this.token}`,
      accept: "application/json",
      ...extra,
    };
  }

  async pace() {
    const gap = MIN_GAP_MS - (this.now() - this.lastCall);
    if (gap > 0) {
      await wait(gap, this.sleep);
    }
  }

  async request(method, path, body) {
    const run = async () => {
      await wait(this.backoff.delayMs, this.sleep);
      let lastStatus = 0;
      for (let attempt = 0; attempt < MAX_ATTEMPTS; attempt += 1) {
        await this.pace();
        this.lastCall = this.now();
        let res;
        try {
          const init = {
            method,
            headers: this.headers(
              body != null ? { "content-type": "application/json" } : {},
            ),
          };
          if (body != null) {
            init.body = JSON.stringify(body);
          }
          res = await this.fetchImpl(`${this.base}${path}`, init);
        } catch {
          lastStatus = 0;
          this.traffic?.status(0, { retry: attempt > 0, method });
          this.backoff.record(0);
          if (attempt + 1 < MAX_ATTEMPTS) {
            continue;
          }
          return { status: 0, json: {}, text: "transport error" };
        }
        lastStatus = res.status;
        const retry = attempt > 0;
        this.traffic?.status(lastStatus, { retry, method });
        const text = await res.text();
        let json = {};
        try {
          json = text ? JSON.parse(text) : {};
        } catch {
          json = {};
        }
        if (this.backoff.shouldRetry(lastStatus) && attempt + 1 < MAX_ATTEMPTS) {
          const retryAfter = res.headers?.get?.("retry-after");
          this.backoff.record(lastStatus, retryAfter);
          // Honour Retry-After on 503 (plan warmup) by waiting for the next
          // poll instead of bursting four more posts.
          if (lastStatus === 503 && retryAfter) {
            return { status: lastStatus, json, text };
          }
          continue;
        }
        if (lastStatus >= 200 && lastStatus < 300) {
          this.backoff.reset();
        } else {
          this.backoff.record(lastStatus, res.headers?.get?.("retry-after"));
        }
        return { status: lastStatus, json, text };
      }
      return { status: lastStatus, json: {}, text: "" };
    };
    const pending = this.queue.then(run, run);
    this.queue = pending.then(
      () => undefined,
      () => undefined,
    );
    return pending;
  }

  get(path) {
    return this.request("GET", path, null);
  }

  post(path, body) {
    return this.request("POST", path, body);
  }
}
