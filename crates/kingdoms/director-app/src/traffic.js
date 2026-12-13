/** Counts of API/webhook traffic for the round-27 artifact. */

export function createTraffic() {
  return {
    webhooks: { received: 0, accepted: 0, badSignature: 0, replay: 0, expired: 0, other: 0 },
    api: { gets: 0, posts: 0, retries: 0, byStatus: {} },
    note(kind) {
      this.webhooks[kind] = (this.webhooks[kind] ?? 0) + 1;
    },
    status(code, { retry = false, method = "GET" } = {}) {
      const key = String(code);
      this.api.byStatus[key] = (this.api.byStatus[key] ?? 0) + 1;
      if (method === "GET") {
        this.api.gets += 1;
      } else {
        this.api.posts += 1;
      }
      if (retry) {
        this.api.retries += 1;
      }
    },
    summary() {
      return {
        webhooks: { ...this.webhooks },
        api: {
          gets: this.api.gets,
          posts: this.api.posts,
          retries: this.api.retries,
          rateLimited: this.api.byStatus["429"] ?? 0,
          byStatus: { ...this.api.byStatus },
        },
      };
    },
  };
}
