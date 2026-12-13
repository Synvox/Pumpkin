const MIN_TOKEN = 32;

function env(name, fallback = "") {
  const v = process.env[name];
  if (v == null) {
    return fallback;
  }
  const t = String(v).trim();
  return t === "" ? fallback : t;
}

function envInt(name, fallback) {
  const n = Number(env(name, ""));
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

function envFlag(name) {
  return /^(1|true|yes|on)$/i.test(env(name, ""));
}

export function loadConfig(overrides = {}) {
  const token =
    overrides.token ?? (env("KINGDOMS_HTTP_TOKEN") || env("KINGDOMS_DIRECTOR_TOKEN"));
  const secret =
    overrides.secret ?? (env("KINGDOMS_HTTP_WEBHOOK_SECRET") || token);
  const cfg = {
    serverUrl: (
      overrides.serverUrl ??
      env("KINGDOMS_SERVER_URL", "http://127.0.0.1:8742")
    ).replace(/\/+$/, ""),
    token,
    secret,
    bind: overrides.bind ?? env("KINGDOMS_DIRECTOR_BIND", "127.0.0.1:8743"),
    pollMs: overrides.pollMs ?? envInt("KINGDOMS_DIRECTOR_POLL_MS", 5_000),
    decisionMs: overrides.decisionMs ?? envInt("KINGDOMS_DIRECTOR_DECISION_MS", 8_000),
    replayWindowSecs:
      overrides.replayWindowSecs ?? envInt("KINGDOMS_REPLAY_WINDOW_SECS", 300),
    chatPerPlayerMs:
      overrides.chatPerPlayerMs ?? envInt("KINGDOMS_CHAT_RATE_MS", 15_000),
    llmUrl: overrides.llmUrl ?? env("KINGDOMS_LLM_URL"),
    llmModel: overrides.llmModel ?? env("KINGDOMS_LLM_MODEL", "mock-narrator"),
    llmToken: overrides.llmToken ?? env("KINGDOMS_LLM_TOKEN"),
    decisionLog: overrides.decisionLog ?? env("KINGDOMS_DECISION_LOG"),
    trafficLog: overrides.trafficLog ?? env("KINGDOMS_TRAFFIC_LOG"),
    quiet: overrides.quiet ?? envFlag("KINGDOMS_DIRECTOR_QUIET"),
  };
  return cfg;
}

export function assertToken(cfg) {
  if (!cfg.token || cfg.token.length < MIN_TOKEN) {
    throw new Error(
      `KINGDOMS_HTTP_TOKEN must be at least ${MIN_TOKEN} characters`,
    );
  }
}

export { MIN_TOKEN };
