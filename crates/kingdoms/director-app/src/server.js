#!/usr/bin/env node
/**
 * Kingdoms AI director. Webhook HMAC in, decision loop out.
 *
 *   KINGDOMS_HTTP_TOKEN=... KINGDOMS_SERVER_URL=http://127.0.0.1:8742 \
 *     node src/server.js
 */

import { createServer } from "node:http";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { loadConfig, assertToken } from "./config.js";
import { KingdomsClient } from "./client.js";
import { createTraffic } from "./traffic.js";
import { createLlm } from "./llm.js";
import { DecisionTrace } from "./trace.js";
import { Director } from "./loop.js";
import { buildMapView, publicMapPayload } from "./map-view.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const MAP_HTML = readFileSync(join(HERE, "../public/map.html"), "utf8");

function readRaw(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let n = 0;
    req.on("data", (c) => {
      n += c.length;
      if (n > 16 * 1024) {
        reject(new Error("too large"));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

function send(res, status, body, type = "text/plain") {
  const payload = typeof body === "string" ? body : JSON.stringify(body);
  res.writeHead(status, {
    "content-type": type,
    "cache-control": "no-store",
    connection: "close",
  });
  res.end(payload);
}

export function parseBind(bind) {
  const s = String(bind);
  if (s.startsWith("[")) {
    const end = s.indexOf("]");
    return { host: s.slice(1, end), port: Number(s.slice(end + 2)) || 8743 };
  }
  const idx = s.lastIndexOf(":");
  if (idx === -1) {
    return { host: "127.0.0.1", port: Number(s) || 8743 };
  }
  return { host: s.slice(0, idx), port: Number(s.slice(idx + 1)) || 8743 };
}

export function createApp(opts = {}) {
  const cfg = loadConfig(opts.config || {});
  if (!opts.skipTokenCheck) {
    assertToken(cfg);
  }
  const traffic = opts.traffic || createTraffic();
  const trace = opts.trace || new DecisionTrace(cfg.decisionLog);
  const client =
    opts.client ||
    new KingdomsClient({
      base: cfg.serverUrl,
      token: cfg.token,
      traffic,
    });
  const llm =
    opts.llm ||
    createLlm({
      url: cfg.llmUrl,
      model: cfg.llmModel,
      token: cfg.llmToken,
    });
  const director = new Director({
    client,
    secret: cfg.secret,
    traffic,
    llm,
    trace,
    replayWindowSecs: cfg.replayWindowSecs,
    chatPerPlayerMs: cfg.chatPerPlayerMs,
  });

  const server = createServer({ keepAlive: false }, (req, res) => {
    const url = new URL(req.url || "/", "http://director.local");
    const path = url.pathname;
    if (req.method === "GET" && (path === "/health" || path === "/")) {
      send(res, 200, { ok: true, launched: director.launched.length }, "application/json");
      return;
    }
    if (req.method === "GET" && (path === "/map" || path === "/map.html")) {
      res.writeHead(200, {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
      });
      res.end(MAP_HTML);
      return;
    }
    if (req.method === "GET" && path === "/map.json") {
      send(res, 200, mapPayload(director), "application/json");
      return;
    }
    if (req.method === "GET" && path === "/map/stream") {
      res.writeHead(200, {
        "content-type": "text/event-stream; charset=utf-8",
        "cache-control": "no-store",
        connection: "keep-alive",
      });
      const push = () => {
        try {
          res.write(`data: ${JSON.stringify(mapPayload(director))}\n\n`);
        } catch {
          // client gone
        }
      };
      push();
      const timer = setInterval(push, cfg.pollMs || 5_000);
      req.on("close", () => clearInterval(timer));
      return;
    }
    if (req.method === "GET" && path === "/model") {
      send(
        res,
        200,
        {
          ...director.model.snapshot(),
          launched: director.launched,
          blockedTowns: [...director.blockedTowns],
        },
        "application/json",
      );
      return;
    }
    if (req.method === "GET" && path === "/traffic") {
      send(res, 200, traffic.summary(), "application/json");
      return;
    }
    if (
      req.method === "POST" &&
      (path === "/" ||
        path === "/webhook" ||
        path === "/webhooks/kingdoms" ||
        path === "/kingdoms/events")
    ) {
      readRaw(req)
        .then(async (raw) => {
          const header =
            req.headers["x-kingdoms-signature"] ||
            req.headers["X-Kingdoms-Signature"] ||
            "";
          const result = await director.ingest(raw, header);
          send(
            res,
            result.status,
            result.error
              ? result.error
              : { ok: true, event: result.event?.event },
            result.error ? "text/plain" : "application/json",
          );
          // Do not run the decision loop on the webhook connection. ACK first;
          // the poll timer applies the new model. That keeps HMAC replies
          // inside the server's 2s webhook timeout so deliveries are not
          // retried as replays.
        })
        .catch((err) => {
          send(res, err.message === "too large" ? 413 : 400, String(err.message || err));
        });
      return;
    }
    send(res, 404, "not found");
  });

  return { cfg, server, director, traffic, trace, mapPayload: () => mapPayload(director) };
}

export function mapPayload(director) {
  return publicMapPayload(
    buildMapView({
      war: director.model.war,
      kingdoms: director.model.kingdoms,
      events: director.model.events,
      decisions: director.trace.lines,
      updatedAt: director.model.updatedAt,
      error: director.model.lastError,
    }),
  );
}

export async function listen(app) {
  const { host, port } = parseBind(app.cfg.bind);
  await new Promise((resolve, reject) => {
    app.server.listen(port, host, (err) => (err ? reject(err) : resolve()));
  });
  app.server.keepAliveTimeout = 1_000;
  app.server.headersTimeout = 5_000;
  app.server.requestTimeout = 8_000;
  app.server.maxRequestsPerSocket = 1;
  const addr = app.server.address();
  const bound =
    typeof addr === "object" && addr
      ? `http://${addr.address}:${addr.port}`
      : `http://${host}:${port}`;
  app.bound = bound;
  if (!app.cfg.quiet) {
    console.log(`kingdoms director listening on ${bound}`);
  }
  const poll = setInterval(() => {
    app.director.tick().catch((err) => {
      app.trace.line({ kind: "poll-error", error: String(err) });
    });
  }, app.cfg.pollMs);
  poll.unref?.();
  app.poll = poll;
  if (app.cfg.trafficLog) {
    const dump = () => {
      try {
        writeFileSync(
          app.cfg.trafficLog,
          `${JSON.stringify(app.traffic.summary(), null, 2)}\n`,
        );
      } catch {
        // ignore
      }
    };
    const trafficTimer = setInterval(dump, 5_000);
    trafficTimer.unref?.();
    app.trafficTimer = trafficTimer;
    app.dumpTraffic = dump;
  }
  app.director.tick().catch(() => undefined);
  return app;
}

function isMain() {
  const entry = process.argv[1] || "";
  return entry.endsWith("server.js") || entry.endsWith("src/server.js");
}

if (isMain()) {
  const app = createApp();
  listen(app).catch((err) => {
    console.error(err);
    process.exit(1);
  });
  const stop = () => {
    if (app.poll) {
      clearInterval(app.poll);
    }
    if (app.trafficTimer) {
      clearInterval(app.trafficTimer);
    }
    app.dumpTraffic?.();
    app.server.close();
    process.exit(0);
  };
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
}
