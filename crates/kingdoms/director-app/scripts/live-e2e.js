#!/usr/bin/env node
/**
 * Live e2e: real pumpkin server + director-app child + raid bot.
 * The director must pick a target from GET /war (not a warmup probe),
 * launch a garrisoned attack, produce a fight with kills on both sides,
 * capture for the attacking kingdom, and receive town_captured.
 *
 * Env: PUMPKIN_BIN, RAID_BOT_BIN, ARTIFACT_DIR
 */
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import {
  mkdtempSync,
  mkdirSync,
  writeFileSync,
  createWriteStream,
  readFileSync,
  existsSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { signatureHeader } from "../src/hmac.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const CRATE_ROOT = resolve(HERE, "../..");
const REPO_ROOT = resolve(CRATE_ROOT, "../..");
const TOKEN = "round28-director-e2e-token-32ch!!";
const SECRET = TOKEN;
const SEED = 20261025;

function log(line) {
  const s = `[e2e] ${line}`;
  console.log(s);
  if (globalThis.__e2eLog) {
    globalThis.__e2eLog.write(`${s}\n`);
  }
}

function pumpLog(text, tag) {
  if (globalThis.__e2eLog) {
    globalThis.__e2eLog.write(text);
  }
  for (const line of text.split(/\r?\n/)) {
    if (
      line &&
      /raid tick|town captured|spawned extra|webhook |SPAWN-|FAIL |e2e |capture hold|capture blocked|melee=/.test(
        line,
      )
    ) {
      console.log(`[e2e] ${tag} ${line}`);
    }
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
      } catch (err) {
        const msg = String(err && err.message ? err.message : err);
        if (!/fetch|ECONN|socket|network/i.test(msg)) {
          reject(err instanceof Error ? err : new Error(msg));
          return;
        }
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

async function getJson(url) {
  const res = await fetch(url, { headers: { connection: "close" } });
  const text = await res.text();
  let json = {};
  try {
    json = text ? JSON.parse(text) : {};
  } catch {
    json = {};
  }
  return { status: res.status, json, text };
}

async function pumpkinGet(port, path) {
  const res = await fetch(`http://127.0.0.1:${port}${path}`, {
    headers: {
      authorization: `Bearer ${TOKEN}`,
      accept: "application/json",
      connection: "close",
    },
  });
  const text = await res.text();
  let json = {};
  try {
    json = text ? JSON.parse(text) : {};
  } catch {
    json = {};
  }
  return { status: res.status, json, text };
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

[networking.bedrock]
enabled = false

[networking.bedrock.nethernet]
enabled = false

[commands]
use_console = true
use_tty = false
`;
}

function findChrome() {
  for (const name of [
    process.env.CHROME_BIN,
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
  ]) {
    if (!name) {
      continue;
    }
    const r = spawnSync("which", [name], { encoding: "utf8" });
    if (r.status === 0) {
      return r.stdout.trim();
    }
  }
  return null;
}

async function screenshotMap(url, dest, snapshot) {
  mkdirSync(dirname(dest), { recursive: true });
  let shotUrl = url;
  if (snapshot) {
    const htmlSrc = join(HERE, "../public/map.html");
    let html = readFileSync(htmlSrc, "utf8");
    html = html.replace(
      "<script>",
      `<script>window.MAP_SNAPSHOT=${JSON.stringify(snapshot)};`,
    );
    const htmlPath = dest.replace(/\.png$/, ".shot.html");
    writeFileSync(htmlPath, html);
    shotUrl = `file://${htmlPath}`;
  }
  const chrome = findChrome();
  if (chrome) {
    const r = spawnSync(
      chrome,
      [
        "--headless=new",
        "--disable-gpu",
        "--no-sandbox",
        "--disable-dev-shm-usage",
        "--hide-scrollbars",
        "--force-device-scale-factor=1",
        "--window-size=1400,900",
        `--screenshot=${dest}`,
        "--virtual-time-budget=2500",
        shotUrl,
      ],
      { encoding: "utf8", timeout: 45_000 },
    );
    if (r.status === 0 && existsSync(dest)) {
      log(`screenshot ${dest} via ${chrome}`);
      return dest;
    }
    log(`chrome screenshot failed status=${r.status} ${r.stderr || r.stdout || ""}`);
  }
  try {
    const { chromium } = await import("playwright");
    const browser = await chromium.launch({ args: ["--no-sandbox"] });
    const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
    await page.goto(shotUrl, { waitUntil: "networkidle", timeout: 20_000 });
    await page.waitForTimeout(1500);
    await page.screenshot({ path: dest, fullPage: true });
    await browser.close();
    log(`screenshot ${dest} via playwright`);
    return dest;
  } catch (err) {
    log(`playwright screenshot failed: ${err && err.message ? err.message : err}`);
  }
  throw new Error(`could not capture ${dest} from ${url}`);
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

function isCapital(id) {
  const t = String(id || "").trim();
  if (t === "0,0" || t === "0:0") {
    return true;
  }
  const parts = t.split(":");
  return parts.length >= 3 && parts[1] === "0" && parts[2] === "0";
}

function isProbe(launch) {
  const reasons = (launch?.reasons || []).join(" ");
  const explain = String(launch?.explain || "");
  return /plan warmup|probes 0,0|war map empty/i.test(`${reasons} ${explain}`);
}

function parseKills(text) {
  const both = [];
  const re = /kills=(\d+)\/(\d+)/g;
  let m;
  while ((m = re.exec(text))) {
    const defK = Number(m[1]);
    const raidK = Number(m[2]);
    if (defK > 0 && raidK > 0) {
      both.push({ defK, raidK });
    }
  }
  return both;
}

async function main() {
  const artifactDir =
    process.env.ARTIFACT_DIR ||
    process.env.KINGDOMS_ARTIFACT_DIR ||
    "/opt/cursor/artifacts";
  mkdirSync(artifactDir, { recursive: true });
  const e2eLog = join(artifactDir, "round28-e2e.log");
  const decisionLog = join(artifactDir, "round28-decision-trace.log");
  const trafficLog = join(artifactDir, "round28-traffic.json");
  writeFileSync(e2eLog, "");
  globalThis.__e2eLog = createWriteStream(e2eLog, { flags: "a" });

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
    KINGDOMS_NIGHT_RAIDS: "0",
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
    pumpLog(text, tag);
  };
  pumpkin.stdout.on("data", (b) => take(b, "pumpkin"));
  pumpkin.stderr.on("data", (b) => take(b, "pumpkin"));

  let directorProc = null;
  let bot = null;
  const botLog = [];
  const stopPumpkin = () => {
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
  };
  const stopBot = () => {
    if (!bot) {
      return;
    }
    try {
      bot.kill("SIGTERM");
    } catch {
      // ignore
    }
  };
  const stopDirector = () => {
    if (!directorProc) {
      return;
    }
    try {
      directorProc.kill("SIGTERM");
    } catch {
      // ignore
    }
  };
  const stop = (code = 0) => {
    stopPumpkin();
    stopBot();
    setTimeout(() => {
      stopDirector();
      process.exit(code);
    }, 1_500);
  };
  process.on("SIGINT", () => stop(1));
  process.on("SIGTERM", () => stop(1));

  try {
    await waitFor(
      () => {
        const text = pumpkinLog.join("");
        if (/Failed to bind/.test(text)) {
          throw new Error("pumpkin bind failed");
        }
        return text.includes("Started server");
      },
      { timeoutMs: 180_000, label: "pumpkin boot" },
    );
    log("pumpkin is up");

    bot = spawn(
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
      pumpLog(text, "bot");
    };
    bot.stdout.on("data", botTake);
    bot.stderr.on("data", botTake);
    bot.on("exit", (code, signal) => {
      log(`bot exit code=${code} signal=${signal}`);
    });

    await waitFor(
      () => {
        const text = botLog.join("");
        const pumpkinText = pumpkinLog.join("");
        if (/join failed/.test(text)) {
          throw new Error(`bot login failed: ${text.slice(-400)}`);
        }
        if (/Wrong teleport id/.test(text) || /Wrong teleport id/.test(pumpkinText)) {
          throw new Error(`bot lost the connection: ${text.slice(-400)}`);
        }
        return (
          text.includes("joined at") ||
          text.includes("standing; holding") ||
          pumpkinText.includes("DirectorBot joined the game")
        );
      },
      { timeoutMs: 90_000, label: "bot join at spawn" },
    );
    log("bot joined at world spawn");

    directorProc = spawn(
      process.execPath,
      [join(HERE, "../src/server.js")],
      {
        env: {
          ...process.env,
          KINGDOMS_SERVER_URL: `http://127.0.0.1:${httpPort}`,
          KINGDOMS_HTTP_TOKEN: TOKEN,
          KINGDOMS_HTTP_WEBHOOK_SECRET: SECRET,
          KINGDOMS_DIRECTOR_BIND: `127.0.0.1:${directorPort}`,
          KINGDOMS_DIRECTOR_POLL_MS: "2000",
          KINGDOMS_DIRECTOR_SIDES: "raven",
          KINGDOMS_DECISION_LOG: decisionLog,
          KINGDOMS_TRAFFIC_LOG: trafficLog,
          KINGDOMS_DIRECTOR_QUIET: "1",
        },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    const directorTake = (buf) => {
      pumpLog(buf.toString(), "director");
    };
    directorProc.stdout.on("data", directorTake);
    directorProc.stderr.on("data", directorTake);
    directorProc.on("exit", (code, signal) => {
      log(`director exit code=${code} signal=${signal}`);
    });

    await waitFor(
      async () => {
        const health = await getJson(`http://127.0.0.1:${directorPort}/health`);
        return health.status === 200 && health.json.ok === true;
      },
      { timeoutMs: 30_000, label: "director health" },
    );
    log(`director on 127.0.0.1:${directorPort}`);

    const warReady = await waitFor(
      async () => {
        const war = await pumpkinGet(httpPort, "/war");
        const towns = war.json?.towns || [];
        const garrisoned = towns.filter((t) => (t.defenders || 0) > 0);
        if (garrisoned.length > 0) {
          return { towns: garrisoned, all: towns };
        }
        log(
          `waiting GET /war towns=${towns.length} defenders=${towns
            .map((t) => `${t.id}:${t.defenders}`)
            .join(",")}`,
        );
        return null;
      },
      { timeoutMs: 120_000, everyMs: 2_000, label: "GET /war towns with garrison" },
    );
    log(
      `war towns=${JSON.stringify(
        warReady.all.map((t) => ({
          id: t.id,
          owner: t.owner,
          defenders: t.defenders,
          keep: t.keep,
          flag: t.flag,
        })),
      )}`,
    );

    const mapUrl = `http://127.0.0.1:${directorPort}/map`;
    await waitFor(
      async () => {
        const map = await getJson(`http://127.0.0.1:${directorPort}/map.json`);
        return map.status === 200 && (map.json?.towns || []).length > 0 ? map.json : null;
      },
      { timeoutMs: 30_000, label: "map.json towns" },
    );
    const peaceMap = await getJson(`http://127.0.0.1:${directorPort}/map.json`);
    writeFileSync(join(artifactDir, "round28-peacetime.json"), `${JSON.stringify(peaceMap.json, null, 2)}\n`);
    await screenshotMap(mapUrl, join(artifactDir, "round28-peacetime.png"), peaceMap.json);
    log("captured peacetime map");

    const launchedAttack = await waitFor(
      async () => {
        const model = await getJson(`http://127.0.0.1:${directorPort}/model`);
        const rows = model.json?.launched || [];
        if (rows.some(isProbe) && rows.filter((row) => !isProbe(row)).length === 0) {
          throw new Error("director launched only the warmup probe of 0,0");
        }
        const launched = rows.filter((row) => !isProbe(row));
        const attack = launched.find((row) => isCapital(row.town)) || launched[0];
        if (attack && attack.defenders > 0) {
          return { attack, launched };
        }
        log(`waiting for capital attack launched=${launched.length}`);
        return null;
      },
      {
        timeoutMs: 360_000,
        everyMs: 2_000,
        label: "director attack from GET /war",
      },
    );
    log(`attack ${JSON.stringify(launchedAttack.attack)}`);

    const warLive = await pumpkinGet(httpPort, "/war");
    const capitalLive =
      (warLive.json?.towns || []).find((t) => isCapital(t.id)) ||
      (warLive.json?.towns || [])[0] ||
      {};
    const keep0 = capitalLive.keep || { x: 10, z: 121 };
    const flag0 = capitalLive.flag || keep0;
    log(
      `live capital keep=${JSON.stringify(keep0)} flag=${JSON.stringify(flag0)} owner=${capitalLive.owner}`,
    );

    const tpLine = `tp DirectorBot ${flag0.x} 175 ${flag0.z}\n`;
    pumpkin.stdin.write(tpLine);
    log(`console ${tpLine.trim()}`);
    await waitFor(
      () => /Teleported DirectorBot to/.test(pumpkinLog.join("")),
      { timeoutMs: 15_000, everyMs: 200, label: "console teleport" },
    );
    log(`bot standing at keep ${flag0.x},175,${flag0.z}`);

    const latched = {
      bothKills: null,
      ravenCapital: false,
      townCaptured: false,
      midSiegeShot: false,
      alarmedShot: false,
      holdShot: false,
      captureShot: false,
    };
    const outcome = await waitFor(
      async () => {
        const model = await getJson(`http://127.0.0.1:${directorPort}/model`);
        const rows = (model.json?.launched || []).filter((row) => !isProbe(row));
        const logText = pumpkinLog.join("");
        const kills = parseKills(logText);
        if (kills.length > 0) {
          latched.bothKills = kills[0];
        }
        const botText = botLog.join("");
        if (/disconnected/.test(botText) && !/TELEPORT/.test(botText)) {
          throw new Error("bot disconnected during the siege");
        }
        const soldiers =
          /SPAWN-SOLDIER/.test(botText) || /melee=[1-9]/.test(logText);
        if (/town captured town=20261025:0:0 .*score=raven/.test(logText)) {
          latched.ravenCapital = true;
        }
        if ((model.json?.events || []).some((e) => e.event === "town_captured")) {
          latched.townCaptured = true;
        }
        const w = await pumpkinGet(httpPort, "/war");
        const capital =
          (w.json?.towns || []).find((t) => isCapital(t.id)) ||
          (w.json?.towns || [])[0];
        const owner = String(capital?.owner || "");
        if (owner === "pillager") {
          throw new Error("capital captured by pillager, not the director kingdom");
        }
        const map = await getJson(`http://127.0.0.1:${directorPort}/map.json`);
        const siege =
          capital?.raid_active ||
          (map.json?.raids || []).length > 0 ||
          capital?.gate_breached ||
          (capital?.occupy_hold || 0) > 0;
        const mapTowns = map.json?.towns || [];
        const mapRaids = map.json?.raids || [];
        const capitalMap =
          mapTowns.find((t) => isCapital(t.id)) || mapTowns[0] || {};
        const raidOnCapital =
          mapRaids.find((r) => isCapital(r.town)) || mapRaids[0];
        const garrisonShown = (capitalMap.garrison || 0) > 0;
        const campNextToTown = Boolean(raidOnCapital?.camp && capitalMap.keep);
        const alarmed = capitalMap.alarm === true;
        const richSiege =
          siege &&
          garrisonShown &&
          campNextToTown &&
          (alarmed ||
            (raidOnCapital?.raiders || 0) > 0 ||
            (capitalMap.defendersAlive || 0) > 0 ||
            raidOnCapital?.mustering === true);
        const retakeForAlarm = latched.midSiegeShot && alarmed && !latched.alarmedShot;
        if ((!latched.midSiegeShot && richSiege) || retakeForAlarm) {
          writeFileSync(
            join(artifactDir, "round28-mid-siege.json"),
            `${JSON.stringify(map.json, null, 2)}\n`,
          );
          await screenshotMap(
            mapUrl,
            join(artifactDir, "round28-mid-siege.png"),
            map.json,
          );
          latched.midSiegeShot = true;
          if (alarmed) {
            latched.alarmedShot = true;
          }
          log(
            `captured mid-siege map garrison=${capitalMap.garrison} alarm=${alarmed} mustering=${raidOnCapital?.mustering} camp=${JSON.stringify(raidOnCapital?.camp)}`,
          );
        }
        const holdingTown = mapTowns.find((t) => {
          const ticks = t.holdTicks || 200;
          const hold = t.occupyHold || 0;
          const pct = t.barWidth != null ? t.barWidth : hold / ticks;
          return hold > 0 && pct > 0.1 && pct < 0.95;
        });
        if (!latched.holdShot && holdingTown) {
          writeFileSync(
            join(artifactDir, "round28-hold.json"),
            `${JSON.stringify(map.json, null, 2)}\n`,
          );
          await screenshotMap(
            mapUrl,
            join(artifactDir, "round28-hold.png"),
            map.json,
          );
          latched.holdShot = true;
          log(
            `captured hold map ${holdingTown.id} ${holdingTown.captureCaption || holdingTown.caption} bar=${holdingTown.barWidth}`,
          );
        }
        if (
          latched.ravenCapital &&
          latched.townCaptured &&
          !latched.captureShot
        ) {
          writeFileSync(
            join(artifactDir, "round28-capture.json"),
            `${JSON.stringify(map.json, null, 2)}\n`,
          );
          await screenshotMap(
            mapUrl,
            join(artifactDir, "round28-capture.png"),
            map.json,
          );
          latched.captureShot = true;
          log(
            `captured after-capture map owner=${owner} towns=${mapTowns.map((t) => `${t.id}:${t.owner}`).join(",")}`,
          );
        }
        if (
          launchedAttack.attack &&
          launchedAttack.attack.defenders > 0 &&
          latched.bothKills &&
          soldiers &&
          latched.ravenCapital &&
          latched.townCaptured &&
          latched.captureShot
        ) {
          return {
            attack: launchedAttack.attack,
            launched: rows,
            kills: latched.bothKills,
            owner: "raven",
            townCaptured: true,
          };
        }
        log(
          `waiting launched=${rows.length} kills=${JSON.stringify(kills.slice(-1))} latched=${JSON.stringify(latched)} soldiers=${soldiers} owner=${owner}`,
        );
        return null;
      },
      {
        timeoutMs: 720_000,
        everyMs: 3_000,
        label: "fight with kills, raven capital capture, town_captured webhook",
      },
    );
    if (!outcome.attack) {
      throw new Error("director did not launch a garrisoned attack from /war");
    }
    log(`attacks=${JSON.stringify(outcome.launched)}`);
    log(`fight ${JSON.stringify(outcome.kills)}`);
    log(`capture ${JSON.stringify({ owner: outcome.owner, event: outcome.townCaptured })}`);
    if (!latched.captureShot) {
      const captureMap = await getJson(`http://127.0.0.1:${directorPort}/map.json`);
      writeFileSync(
        join(artifactDir, "round28-capture.json"),
        `${JSON.stringify(captureMap.json, null, 2)}\n`,
      );
      await screenshotMap(
        mapUrl,
        join(artifactDir, "round28-capture.png"),
        captureMap.json,
      );
      latched.captureShot = true;
      log("captured after-capture map (fallback)");
    }
    if (!latched.midSiegeShot) {
      throw new Error("mid-siege map screenshot was not taken");
    }
    if (!latched.holdShot) {
      throw new Error("capture-hold map screenshot was not taken");
    }

    const chatBody = JSON.stringify({
      event: "player_chat",
      id: "e2e-chat-1",
      ts: Math.floor(Date.now() / 1000),
      player: "DirectorBot",
      message: "who is attacking the capital?",
    });
    const header = await signatureHeader(SECRET, chatBody);
    const ingest = await fetch(`http://127.0.0.1:${directorPort}/webhook`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-kingdoms-signature": header,
        connection: "close",
      },
      body: chatBody,
    });
    log(`ingest chat ${ingest.status}`);
    await waitFor(
      async () => {
        const chat = await pumpkinGet(httpPort, "/chat");
        const answered = (chat.json?.chat || []).some(
          (l) =>
            l.kind === "herald" &&
            /DirectorBot|Marshal|marches|bound/.test(l.message),
        );
        return answered ? chat.json : null;
      },
      { timeoutMs: 30_000, label: "chat reply" },
    );

    const traffic = await getJson(`http://127.0.0.1:${directorPort}/traffic`);
    writeFileSync(trafficLog, `${JSON.stringify(traffic.json, null, 2)}\n`);
    log(`traffic ${JSON.stringify(traffic.json)}`);
    const byStatus = traffic.json?.api?.byStatus || {};
    const unavailable = byStatus["503"] || 0;
    log(
      `503s=${unavailable} (POST /attacks plan-not-ready warmup; Retry-After: 2; not the map)`,
    );
    const hooks = traffic.json?.webhooks || {};
    const received = hooks.received || 0;
    const replay = hooks.replay || 0;
    if (replay > 3 && received > 0 && replay / received > 0.15) {
      throw new Error(
        `webhook replay count too high: replay=${replay} received=${received}`,
      );
    }
    log("e2e ok: attack from /war, fight with kills, raven capture, town_captured, low replays");

    stopBot();
    try {
      pumpkin.stdin.write("stop\n");
    } catch {
      // ignore
    }
    await new Promise((r) => setTimeout(r, 2_000));
    pumpkin.kill("SIGTERM");
    await new Promise((r) => setTimeout(r, 1_000));
    stopDirector();
  } catch (err) {
    log(`FAIL ${err.stack || err}`);
    stopBot();
    stopPumpkin();
    setTimeout(() => {
      stopDirector();
      process.exitCode = 1;
      process.exit(1);
    }, 1_500);
    return;
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
