#!/usr/bin/env node
/**
 * Live e2e: real pumpkin server + director-app.
 * Launches at least one attack, waits for a client-visible fight and a capture,
 * and answers a chat message.
 *
 * Env: PUMPKIN_BIN, RAID_BOT_BIN, ARTIFACT_DIR, KINGDOMS_E2E_SECONDS
 */
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import {
  mkdtempSync,
  mkdirSync,
  writeFileSync,
  appendFileSync,
  readFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createApp, listen } from "../src/server.js";
import { signatureHeader } from "../src/hmac.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const CRATE_ROOT = resolve(HERE, "../..");
const REPO_ROOT = resolve(CRATE_ROOT, "../..");
const TOKEN = "round27-director-e2e-token-32ch!!";
const SECRET = TOKEN;
const SEED = 20261025;

function log(line) {
  const s = `[e2e] ${line}`;
  console.log(s);
  if (globalThis.__e2eLogPath) {
    appendFileSync(globalThis.__e2eLogPath, `${s}\n`);
  }
}

function findBin(name, envName) {
  if (process.env[envName]) {
    return process.env[envName];
  }
  const target = process.env.CARGO_TARGET_DIR || join(REPO_ROOT, "target");
  for (const profile of ["debug", "release"]) {
    const p = join(target, profile, name);
    try {
      readFileSync(p);
      return p;
    } catch {
      // missing
    }
  }
  return null;
}

function cargoBuild(args) {
  log(`cargo ${args.join(" ")}`);
  const r = spawnSync("cargo", args, {
    cwd: REPO_ROOT,
    stdio: "inherit",
    env: process.env,
  });
  if (r.status !== 0) {
    throw new Error(`cargo ${args.join(" ")} failed`);
  }
}

function waitFor(fn, { timeoutMs, everyMs = 500, label = "condition" }) {
  const start = Date.now();
  return new Promise((resolve, reject) => {
    const tick = async () => {
      try {
        const v = await fn();
        if (v) {
          resolve(v);
          return;
        }
      } catch {
        // keep waiting
      }
      if (Date.now() - start > timeoutMs) {
        reject(new Error(`timed out waiting for ${label}`));
        return;
      }
      setTimeout(tick, everyMs);
    };
    tick();
  });
}

function pumpkinToml() {
  return `
seed = "${SEED}"
allow_nether = false
allow_end = false
allow_chat_reports = false
spawn_protection = 0

[networking.java]
enabled = true
address = "127.0.0.1:${globalThis.__mcPort}"
encryption = false
online_mode = false
view_distance = 16
simulation_distance = 10
max_players = 8

[commands]
use_console = true
use_tty = false
`;
}

function pickPort() {
  return new Promise((resolve) => {
    const s = createServer();
    s.listen(0, "127.0.0.1", () => {
      const port = s.address().port;
      s.close(() => resolve(port));
    });
  });
}

async function main() {
  const artifactDir =
    process.env.ARTIFACT_DIR ||
    process.env.KINGDOMS_ARTIFACT_DIR ||
    "/opt/cursor/artifacts";
  mkdirSync(artifactDir, { recursive: true });
  const e2eLog = join(artifactDir, "round27-e2e.log");
  const decisionLog = join(artifactDir, "round27-decision-trace.log");
  const trafficLog = join(artifactDir, "round27-traffic.json");
  writeFileSync(e2eLog, "");
  globalThis.__e2eLogPath = e2eLog;

  let pumpkinBin = findBin("pumpkin", "PUMPKIN_BIN");
  let botBin = findBin("kingdoms-raid-bot", "RAID_BOT_BIN");
  if (!pumpkinBin) {
    cargoBuild(["build", "-p", "pumpkin"]);
    pumpkinBin = findBin("pumpkin", "PUMPKIN_BIN");
  }
  if (!botBin) {
    cargoBuild(["build", "-p", "pumpkin-kingdoms", "--bin", "kingdoms-raid-bot"]);
    botBin = findBin("kingdoms-raid-bot", "RAID_BOT_BIN");
  }
  if (!pumpkinBin || !botBin) {
    throw new Error("missing pumpkin or kingdoms-raid-bot binaries");
  }
  log(`pumpkin=${pumpkinBin}`);
  log(`raid-bot=${botBin}`);

  const mcPort = await pickPort();
  const httpPort = await pickPort();
  const directorPort = await pickPort();
  globalThis.__mcPort = mcPort;
  const worldDir = mkdtempSync(join(tmpdir(), "kingdoms-director-e2e-"));
  writeFileSync(join(worldDir, "pumpkin.toml"), pumpkinToml());
  log(`world=${worldDir} mc=${mcPort} http=${httpPort} director=${directorPort}`);

  const serverEnv = {
    ...process.env,
    KINGDOMS_HTTP: "1",
    KINGDOMS_HTTP_TOKEN: TOKEN,
    KINGDOMS_HTTP_BIND: `127.0.0.1:${httpPort}`,
    KINGDOMS_HTTP_WEBHOOK: `http://127.0.0.1:${directorPort}/webhook`,
    KINGDOMS_HTTP_WEBHOOK_SECRET: SECRET,
    KINGDOMS_WAR_CLOCK: "0",
    KINGDOMS_HOLD_TICKS: "20",
    KINGDOMS_SOAK_LOG: join(worldDir, "soak.csv"),
    RUST_LOG: process.env.RUST_LOG || "info",
  };

  const pumpkin = spawn(pumpkinBin, [], {
    cwd: worldDir,
    env: serverEnv,
    stdio: ["pipe", "pipe", "pipe"],
  });
  const pumpkinLog = [];
  const take = (buf, tag) => {
    const text = buf.toString();
    pumpkinLog.push(text);
    appendFileSync(e2eLog, text);
    for (const line of text.split(/\r?\n/)) {
      if (line) {
        log(`${tag} ${line}`);
      }
    }
  };
  pumpkin.stdout.on("data", (b) => take(b, "pumpkin"));
  pumpkin.stderr.on("data", (b) => take(b, "pumpkin"));

  const stop = (code = 0) => {
    try {
      pumpkin.stdin.write("stop\n");
    } catch {
      // ignore
    }
    try {
      pumpkin.kill("SIGTERM");
    } catch {
      // ignore
    }
    process.exit(code);
  };
  process.on("SIGINT", () => stop(1));
  process.on("SIGTERM", () => stop(1));

  try {
    await waitFor(
      () => pumpkinLog.join("").includes("Started server"),
      { timeoutMs: 180_000, label: "pumpkin boot" },
    );
    log("pumpkin is up");

    const app = createApp({
      config: {
        serverUrl: `http://127.0.0.1:${httpPort}`,
        token: TOKEN,
        secret: SECRET,
        bind: `127.0.0.1:${directorPort}`,
        pollMs: 2_000,
        decisionLog,
        trafficLog,
        quiet: true,
      },
    });
    await listen(app);
    log(`director on ${app.bound}`);

    await waitFor(
      async () => {
        const war = await app.director.client.get("/war");
        return war.status === 200;
      },
      { timeoutMs: 30_000, label: "director HTTP API" },
    );

    const botLog = [];
    const bot = spawn(
      botBin,
      [
        "--host",
        `127.0.0.1:${mcPort}`,
        "--name",
        "DirectorBot",
        "--x",
        "10",
        "--y",
        "80",
        "--z",
        "121",
        "--seconds",
        "900",
        "--kingdom",
        "raven",
        "--command",
        "kingdom join raven",
      ],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    const botTake = (buf) => {
      const text = buf.toString();
      botLog.push(text);
      appendFileSync(e2eLog, text);
      for (const line of text.split(/\r?\n/)) {
        if (line) {
          log(`bot ${line}`);
        }
      }
    };
    bot.stdout.on("data", botTake);
    bot.stderr.on("data", botTake);

    await waitFor(
      () => botLog.join("").includes("joined at") || botLog.join("").includes("TELEPORT"),
      { timeoutMs: 60_000, label: "bot join" },
    );

    try {
      pumpkin.stdin.write("op DirectorBot\n");
    } catch {
      // console may not be ready
    }

    await app.director.tick();

    await waitFor(
      () => {
        const n = app.director.launched.length;
        if (n > 0) {
          return true;
        }
        const planReady = pumpkinLog.join("").includes("kingdoms plan ready");
        const last = app.director.trace.lines.at(-1) || "";
        log(`waiting attack launched=${n} planReady=${planReady} last=${last}`);
        return false;
      },
      { timeoutMs: 900_000, everyMs: 4_000, label: "director attack" },
    );
    log(`attacks=${JSON.stringify(app.director.launched)}`);

    const war = (await app.director.client.get("/war")).json;
    const capital =
      (war.towns || []).find((t) => String(t.id).endsWith(":0:0")) ||
      (war.towns || [])[0] ||
      { id: "0,0", owner: "alder", keep: { x: 0, z: 0 }, flag: { x: 0, z: 0 } };
    const keep = capital.keep || { x: 0, z: 0 };
    const flag = capital.flag || keep;
    log(`capital=${capital.id} owner=${capital.owner} keep=${keep.x},${keep.z}`);
    try {
      pumpkin.stdin.write(`tp DirectorBot ${flag.x} 80 ${flag.z}\n`);
    } catch {
      // ignore
    }

    const fight = await waitFor(
      async () => {
        const sieges = await app.director.client.get("/sieges");
        const towns = sieges.json?.sieges || [];
        const active = towns.filter((t) => t.raid_active);
        const botText = botLog.join("");
        const visible =
          /SPAWN-SOLDIER|SPAWN-HOSTILE/.test(botText) ||
          active.some((t) => (t.raiders || 0) > 0 || t.live === true);
        if (visible) {
          return { sieges: active, botText };
        }
        log(
          `waiting fight sieges=${active.length} raiders=${active.map((t) => t.raiders)} live=${active.map((t) => t.live)}`,
        );
        return null;
      },
      { timeoutMs: 240_000, everyMs: 2_000, label: "client-visible fight" },
    );
    log(`fight visible sieges=${fight.sieges.length}`);

    const chatBody = JSON.stringify({
      event: "player_chat",
      id: "e2e-chat-1",
      ts: Math.floor(Date.now() / 1000),
      player: "DirectorBot",
      message: "who is attacking the capital?",
    });
    const header = await signatureHeader(SECRET, chatBody);
    const ingest = await app.director.ingest(chatBody, header);
    log(`ingest chat ${ingest.status}`);
    await app.director.tick();
    await waitFor(
      () => app.director.replies.length > 0,
      { timeoutMs: 15_000, label: "chat reply" },
    );
    const chat = await app.director.client.get("/chat");
    log(`GET /chat ${JSON.stringify(chat.json)}`);
    const answered = (chat.json?.chat || []).some(
      (l) => l.kind === "herald" && /DirectorBot|Marshal|marches|bound/.test(l.message),
    );
    if (!answered && app.director.replies.length === 0) {
      throw new Error("director did not answer chat");
    }

    const captured = await waitFor(
      async () => {
        const w = await app.director.client.get("/war");
        const flipped = (w.json?.towns || []).some(
          (t) => t.id === capital.id && t.owner !== capital.owner,
        );
        const event = app.director.model.events.some((e) => e.event === "town_captured");
        const occupy = (w.json?.towns || []).some(
          (t) => t.raid_active && (t.occupy_hold || 0) > 0,
        );
        if (flipped || event) {
          return { flipped, event, occupy };
        }
        log(
          `waiting capture occupy=${occupy} owners=${(w.json?.towns || [])
            .map((t) => `${t.id}:${t.owner}`)
            .join(",")}`,
        );
        return null;
      },
      { timeoutMs: 360_000, everyMs: 3_000, label: "town capture" },
    );
    log(`capture ${JSON.stringify(captured)}`);

    writeFileSync(
      trafficLog,
      `${JSON.stringify(app.traffic.summary(), null, 2)}\n`,
    );
    log(`traffic ${JSON.stringify(app.traffic.summary())}`);
    log("e2e ok: attack, fight, capture, chat");

    try {
      bot.kill("SIGTERM");
    } catch {
      // ignore
    }
    try {
      pumpkin.stdin.write("stop\n");
    } catch {
      // ignore
    }
    await new Promise((r) => setTimeout(r, 2_000));
    pumpkin.kill("SIGTERM");
    if (app.poll) {
      clearInterval(app.poll);
    }
    if (app.trafficTimer) {
      clearInterval(app.trafficTimer);
    }
    app.server.close();
  } catch (err) {
    log(`FAIL ${err.stack || err}`);
    try {
      pumpkin.kill("SIGTERM");
    } catch {
      // ignore
    }
    process.exitCode = 1;
    setTimeout(() => process.exit(1), 1_000);
    return;
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
