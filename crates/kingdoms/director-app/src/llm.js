/**
 * Pluggable LLM hook for chat replies and narrative. Off unless KINGDOMS_LLM_URL
 * is set. Tests inject a mock. No API keys are read from disk or committed.
 */

export function templateReply(ctx) {
  return null;
}

/**
 * @param {{ url?: string, model?: string, token?: string, fetchImpl?: Function, mock?: Function }} opts
 */
export function createLlm(opts = {}) {
  const mock = opts.mock;
  if (typeof mock === "function") {
    return {
      enabled: true,
      kind: "mock",
      async reply(ctx) {
        return mock(ctx);
      },
    };
  }
  const url = String(opts.url || "").trim();
  if (!url) {
    return {
      enabled: false,
      kind: "off",
      async reply() {
        return null;
      },
    };
  }
  const fetchImpl = opts.fetchImpl || globalThis.fetch;
  const model = opts.model || "mock-narrator";
  return {
    enabled: true,
    kind: "http",
    async reply(ctx) {
      try {
        const headers = { "content-type": "application/json" };
        if (opts.token) {
          headers.authorization = `Bearer ${opts.token}`;
        }
        const res = await fetchImpl(url, {
          method: "POST",
          headers,
          body: JSON.stringify({
            model,
            messages: [
              {
                role: "system",
                content:
                  "You are a medieval war marshal. Reply in one short sentence, no more than 200 characters.",
              },
              {
                role: "user",
                content: `${ctx.player} said: ${ctx.message}`,
              },
            ],
          }),
        });
        if (!res.ok) {
          return null;
        }
        const json = await res.json();
        const text =
          json?.choices?.[0]?.message?.content ||
          json?.message ||
          json?.text ||
          null;
        if (typeof text !== "string") {
          return null;
        }
        const clipped = text.trim().replace(/[\r\n\t]/g, " ").slice(0, 256);
        return clipped || null;
      } catch {
        return null;
      }
    },
  };
}

export { templateReply as defaultTemplate };
