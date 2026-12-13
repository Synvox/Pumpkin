//! Tiny Sails-side client for the kingdoms HTTP director.
//!
//! Event in (webhook) → decision (pick a quiet enemy town) → action out
//! (`POST /attacks`, `POST /chat`, optional `POST /adventures`).
//!
//! ```text
//! kingdoms-mock-director --self-test --log /tmp/round26-e2e.log
//!
//! KINGDOMS_HTTP_TOKEN=<32+ chars> KINGDOMS_HTTP_WEBHOOK=http://127.0.0.1:8743/
//! kingdoms-mock-director --base http://127.0.0.1:8742 --token <same> --town 0,0 --listen 127.0.0.1:8743
//!
//! kingdoms-mock-director --soak-seconds 720 --listen 127.0.0.1:8743 --log /tmp/soak.json
//! ```

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines
)]

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::post;
use pumpkin_kingdoms::http::{
    MIN_TOKEN_LEN, director_router, pick_attack_target, verify_signature,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;

struct Args {
    base: String,
    token: String,
    town: String,
    kingdom: String,
    size: u16,
    defenders: u16,
    listen: Option<String>,
    secret: String,
    self_test: bool,
    soak_seconds: u64,
    army: Option<(u16, u16)>,
    log: Option<PathBuf>,
}

fn arg_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].as_str())
        .or_else(|| {
            args.iter()
                .find_map(|a| a.strip_prefix(&format!("{flag}=")))
        })
}

fn parse_args() -> Result<Args, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "kingdoms-mock-director [--self-test] [--soak-seconds N] [--army N] [--base URL] [--token TOKEN] [--kingdom alder] [--town 0,0] [--size 24] [--defenders 8] [--listen 127.0.0.1:8743] [--secret SECRET] [--log FILE]"
        );
        std::process::exit(0);
    }
    let self_test = args.iter().any(|a| a == "--self-test");
    let soak_seconds = arg_value(&args, "--soak-seconds")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let army = arg_value(&args, "--army").and_then(|s| {
        let n: u16 = s.parse().ok()?;
        Some((n, n))
    });
    let token = arg_value(&args, "--token")
        .map(ToOwned::to_owned)
        .or_else(|| env::var("KINGDOMS_HTTP_TOKEN").ok())
        .unwrap_or_else(|| {
            if self_test {
                "a".repeat(MIN_TOKEN_LEN)
            } else {
                String::new()
            }
        });
    if token.len() < MIN_TOKEN_LEN {
        return Err(format!(
            "need --token or KINGDOMS_HTTP_TOKEN ({MIN_TOKEN_LEN}+ chars)"
        ));
    }
    let secret = arg_value(&args, "--secret")
        .map(ToOwned::to_owned)
        .or_else(|| env::var("KINGDOMS_HTTP_WEBHOOK_SECRET").ok())
        .unwrap_or_else(|| token.clone());
    Ok(Args {
        base: arg_value(&args, "--base")
            .unwrap_or("http://127.0.0.1:8742")
            .trim_end_matches('/')
            .to_owned(),
        token,
        town: arg_value(&args, "--town").unwrap_or("0,0").to_owned(),
        kingdom: arg_value(&args, "--kingdom").unwrap_or("alder").to_owned(),
        size: arg_value(&args, "--size")
            .and_then(|s| s.parse().ok())
            .unwrap_or(24),
        defenders: arg_value(&args, "--defenders")
            .and_then(|s| s.parse().ok())
            .unwrap_or(8),
        listen: arg_value(&args, "--listen").map(ToOwned::to_owned),
        secret,
        self_test,
        soak_seconds,
        army,
        log: arg_value(&args, "--log").map(PathBuf::from),
    })
}

struct HookState {
    secret: String,
    ok: AtomicBool,
    body: Mutex<Option<Value>>,
    received: AtomicU64,
    rejected: AtomicU64,
    by_event: Mutex<HashMap<String, u64>>,
}

async fn receive_hook(
    State(state): State<Arc<HookState>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let header = headers
        .get("x-kingdoms-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !verify_signature(&state.secret, &body, header) {
        eprintln!("webhook HMAC mismatch header={header}");
        state.rejected.fetch_add(1, Ordering::Relaxed);
        return (axum::http::StatusCode::UNAUTHORIZED, "bad signature");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let name = parsed
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    println!("webhook {parsed}");
    *state.body.lock().await = Some(parsed);
    state.ok.store(true, Ordering::Relaxed);
    state.received.fetch_add(1, Ordering::Relaxed);
    let mut map = state.by_event.lock().await;
    *map.entry(name).or_insert(0) += 1;
    (axum::http::StatusCode::OK, "ok")
}

struct Log {
    lines: Vec<String>,
    path: Option<PathBuf>,
}

impl Log {
    const fn new(path: Option<PathBuf>) -> Self {
        Self {
            lines: Vec::new(),
            path,
        }
    }

    fn line(&mut self, s: impl Into<String>) {
        let s = s.into();
        println!("{s}");
        self.lines.push(s);
    }

    fn flush(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut file = fs::File::create(path).expect("log file");
        for line in &self.lines {
            writeln!(file, "{line}").ok();
        }
    }
}

async fn get_json(
    client: &reqwest::Client,
    base: &str,
    path: &str,
    auth: &str,
) -> Result<(u16, Value), String> {
    let resp = client
        .get(format!("{base}{path}"))
        .header("Authorization", auth)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let json = resp.json().await.unwrap_or(json!({}));
    Ok((status, json))
}

async fn post_json(
    client: &reqwest::Client,
    base: &str,
    path: &str,
    auth: &str,
    body: &Value,
) -> Result<(u16, String), String> {
    let resp = client
        .post(format!("{base}{path}"))
        .header("Authorization", auth)
        .header("content-type", "application/json")
        .json(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    Ok((status, text))
}

fn decide(kingdom: &str, war: &Value, fallback_town: &str) -> (String, String) {
    let towns = war
        .get("towns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let target = pick_attack_target(kingdom, &towns).unwrap_or_else(|| fallback_town.to_owned());
    let herald = format!("{kingdom} marches on {target}.");
    (target, herald)
}

fn town_id_is_capital(id: &str) -> bool {
    let t = id.trim();
    if t == "0,0" || t == "0:0" {
        return true;
    }
    let mut parts = t.split(':');
    let _seed = parts.next();
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some("0"), Some("0"), None)
    )
}

fn capital_raid_active(war: &Value) -> bool {
    war.get("towns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|t| {
            t.get("id")
                .and_then(Value::as_str)
                .is_some_and(town_id_is_capital)
                && t.get("raid_active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        })
}

/// POST `/attacks` as the kingdom that does not own the capital. 409s while
/// the soak's capital raid is already running on 0,0.
fn soak_attack_kingdom(war: &Value) -> &'static str {
    let owner = war
        .get("towns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|t| {
            t.get("id")
                .and_then(Value::as_str)
                .is_some_and(town_id_is_capital)
        })
        .and_then(|t| t.get("owner").and_then(Value::as_str))
        .unwrap_or("alder");
    if owner.eq_ignore_ascii_case("raven") {
        "alder"
    } else {
        "raven"
    }
}

#[derive(Default)]
struct ActionCounts {
    accepted: u64,
    rate_limited: u64,
    conflict: u64,
    unavailable: u64,
    other: u64,
    posted: u64,
}

impl ActionCounts {
    const fn record(&mut self, status: u16) {
        self.posted += 1;
        match status {
            200 => self.accepted += 1,
            429 => self.rate_limited += 1,
            409 => self.conflict += 1,
            503 => self.unavailable += 1,
            _ => self.other += 1,
        }
    }

    fn json(&self) -> Value {
        json!({
            "posted": self.posted,
            "accepted": self.accepted,
            "rate_limited": self.rate_limited,
            "conflict": self.conflict,
            "unavailable": self.unavailable,
            "other": self.other,
        })
    }
}

struct SoakCounts {
    attacks: ActionCounts,
    chat: ActionCounts,
    adventures: ActionCounts,
    army: ActionCounts,
    raids: ActionCounts,
}

impl SoakCounts {
    fn new() -> Self {
        Self {
            attacks: ActionCounts::default(),
            chat: ActionCounts::default(),
            adventures: ActionCounts::default(),
            army: ActionCounts::default(),
            raids: ActionCounts::default(),
        }
    }

    fn bucket(&mut self, path: &str) -> &mut ActionCounts {
        if path.starts_with("/attacks") {
            &mut self.attacks
        } else if path.starts_with("/chat") {
            &mut self.chat
        } else if path.starts_with("/adventures") {
            &mut self.adventures
        } else if path.starts_with("/army") {
            &mut self.army
        } else {
            &mut self.raids
        }
    }
}

async fn post_counted(
    client: &reqwest::Client,
    base: &str,
    path: &str,
    auth: &str,
    body: &Value,
    counts: &mut SoakCounts,
    log: &mut Log,
) -> u16 {
    match post_json(client, base, path, auth, body).await {
        Ok((status, text)) => {
            counts.bucket(path).record(status);
            log.line(format!("POST {path} {status} {text}"));
            status
        }
        Err(err) => {
            counts.bucket(path).record(0);
            log.line(format!("POST {path} failed: {err}"));
            0
        }
    }
}

async fn soak_loop(
    client: &reqwest::Client,
    base: &str,
    auth: &str,
    args: &Args,
    hook: Option<Arc<HookState>>,
    log: &mut Log,
) -> Value {
    let mut counts = SoakCounts::new();
    let (raid_size, raid_defenders) = args.army.unwrap_or((args.size, args.defenders));
    if let Some((size, defenders)) = args.army {
        // Branch HTTP. Master's overlay is `/kingdom army` from the soak bot.
        let _ = post_counted(
            client,
            base,
            "/army",
            auth,
            &json!({ "size": size, "defenders": defenders }),
            &mut counts,
            log,
        )
        .await;
    }
    let duration = Duration::from_secs(args.soak_seconds.max(1));
    let start = tokio::time::Instant::now();
    let mut next_action = start;
    let mut last_war = json!({});
    let mut polls = 0u64;
    while tokio::time::Instant::now() < start + duration {
        match get_json(client, base, "/war", auth).await {
            Ok((status, json)) => {
                polls += 1;
                last_war = json;
                if polls == 1 || polls.is_multiple_of(12) {
                    log.line(format!(
                        "GET /war {status} tick={} towns={} webhook={}",
                        last_war.get("tick").unwrap_or(&Value::Null),
                        last_war
                            .get("towns")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len),
                        last_war.get("webhook").unwrap_or(&Value::Null)
                    ));
                }
            }
            Err(err) => log.line(format!("GET /war failed: {err}")),
        }
        if tokio::time::Instant::now() >= next_action {
            let herald = format!("Herald minute {}.", start.elapsed().as_secs() / 60 + 1);
            let _ = post_counted(
                client,
                base,
                "/chat",
                auth,
                &json!({ "name": "Herald", "message": herald }),
                &mut counts,
                log,
            )
            .await;
            // Default soak: pillager `/raids` occupies (refill + plate).
            // Packed 200 vs 200: start the war-clock first front
            // (raven-on-alder `/attacks`). Master's HTTP has no `/attacks`;
            // fall back to `/raids` at the army size so that side still fights.
            // Still POST `/attacks` every minute: 409 once the raid is running.
            if !capital_raid_active(&last_war) && args.army.is_none() {
                let _ = post_counted(
                    client,
                    base,
                    "/raids",
                    auth,
                    &json!({
                        "town": "0,0",
                        "size": args.size,
                        "defenders": args.defenders,
                        "side": "pillager",
                    }),
                    &mut counts,
                    log,
                )
                .await;
            }
            let attack = json!({
                "kingdom": soak_attack_kingdom(&last_war),
                "town": "0,0",
                "size": raid_size,
                "defenders": raid_defenders,
            });
            let attack_status =
                post_counted(client, base, "/attacks", auth, &attack, &mut counts, log).await;
            if args.army.is_some()
                && !capital_raid_active(&last_war)
                && !matches!(attack_status, 200..=299 | 409)
            {
                let _ = post_counted(
                    client,
                    base,
                    "/raids",
                    auth,
                    &json!({
                        "town": "0,0",
                        "size": raid_size,
                        "defenders": raid_defenders,
                        "side": "pillager",
                    }),
                    &mut counts,
                    log,
                )
                .await;
            }
            let _ = post_counted(
                client,
                base,
                "/adventures",
                auth,
                &json!({ "kind": "bandit_raid", "town": "0,0", "size": 8 }),
                &mut counts,
                log,
            )
            .await;
            next_action += Duration::from_secs(60);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let hook_json = if let Some(state) = hook {
        let by_event = state.by_event.lock().await.clone();
        json!({
            "delivered": state.received.load(Ordering::Relaxed),
            "rejected": state.rejected.load(Ordering::Relaxed),
            "by_event": by_event,
        })
    } else {
        json!({ "delivered": 0, "rejected": 0, "by_event": {} })
    };
    let webhook = last_war.get("webhook").cloned().unwrap_or(json!({}));
    json!({
        "polls": polls,
        "capital_raid_active": capital_raid_active(&last_war),
        "webhook_server": webhook,
        "webhook_received": hook_json,
        "actions": {
            "attacks": counts.attacks.json(),
            "chat": counts.chat.json(),
            "adventures": counts.adventures.json(),
            "army": counts.army.json(),
            "raids": counts.raids.json(),
            "accepted": counts.attacks.accepted
                + counts.chat.accepted
                + counts.adventures.accepted
                + counts.army.accepted
                + counts.raids.accepted,
            "rate_limited": counts.attacks.rate_limited
                + counts.chat.rate_limited
                + counts.adventures.rate_limited
                + counts.army.rate_limited
                + counts.raids.rate_limited,
        },
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };
    let mut log = Log::new(args.log.clone());
    pumpkin_kingdoms::webhook::install_crypto();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .expect("http client");
    let auth = format!("Bearer {}", args.token);

    let mut base = args.base.clone();
    if args.self_test {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("self-test bind");
        let addr: SocketAddr = listener.local_addr().expect("addr");
        base = format!("http://{addr}");
        let app = director_router(args.token.clone(), 200);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        log.line(format!("self-test API on {base}"));
    }

    let hook_state = {
        let listen = if args.self_test {
            Some("127.0.0.1:0".to_owned())
        } else {
            args.listen.clone()
        };
        if let Some(listen) = listen {
            let state = Arc::new(HookState {
                secret: args.secret.clone(),
                ok: AtomicBool::new(false),
                body: Mutex::new(None),
                received: AtomicU64::new(0),
                rejected: AtomicU64::new(0),
                by_event: Mutex::new(HashMap::new()),
            });
            let listener = match tokio::net::TcpListener::bind(&listen).await {
                Ok(l) => l,
                Err(err) => {
                    eprintln!("webhook listen {listen}: {err}");
                    return ExitCode::from(1);
                }
            };
            let addr = listener.local_addr().expect("hook addr");
            log.line(format!("listening for webhooks on {addr}"));
            if args.self_test {
                pumpkin_kingdoms::webhook::start_worker(
                    format!("http://{addr}/"),
                    args.secret.clone(),
                );
            }
            let app = Router::new()
                .route("/", post(receive_hook))
                .with_state(Arc::clone(&state));
            tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            Some(state)
        } else {
            None
        }
    };

    if args.soak_seconds > 0 {
        let summary = soak_loop(&client, &base, &auth, &args, hook_state, &mut log).await;
        log.line(format!("soak summary {summary}"));
        log.flush();
        if let Some(path) = &args.log {
            let json_path = path.with_extension("summary.json");
            if let Ok(text) = serde_json::to_string_pretty(&summary) {
                let _ = fs::write(json_path, text);
            }
        }
        return ExitCode::SUCCESS;
    }

    for path in [
        "/war",
        "/war/map",
        "/kingdoms",
        "/towns",
        "/sieges",
        "/army",
        "/players",
        "/chat",
    ] {
        match get_json(&client, &base, path, &auth).await {
            Ok((status, json)) => log.line(format!("GET {path} {status} {json}")),
            Err(err) => {
                log.line(format!("GET {path} failed: {err}"));
                log.flush();
                return ExitCode::from(1);
            }
        }
    }

    let denied = client
        .get(format!("{base}/war"))
        .send()
        .await
        .map_or(0, |r| r.status().as_u16());
    log.line(format!("GET /war without token {denied}"));
    if denied != 401 {
        log.line("expected 401 without bearer");
        log.flush();
        return ExitCode::from(1);
    }

    let war = get_json(&client, &base, "/war", &auth)
        .await
        .ok()
        .map(|(_, v)| v)
        .unwrap_or(json!({}));
    let (target, herald) = decide(&args.kingdom, &war, &args.town);
    log.line(format!(
        "decision kingdom={} target={} herald={herald}",
        args.kingdom, target
    ));

    if args.self_test {
        pumpkin_kingdoms::webhook::enqueue_event(
            "town_captured",
            json!({
                "event": "town_captured",
                "tick": 2400,
                "note": format!("{target} captured by raven"),
            }),
        );
        log.line("event in: town_captured");
    }

    for (path, body) in [
        ("/chat", json!({ "name": "Sir Aldric", "message": herald })),
        (
            "/army",
            json!({ "size": args.size, "defenders": args.defenders }),
        ),
        (
            "/attacks",
            json!({
                "kingdom": args.kingdom,
                "town": target,
                "size": args.size,
                "defenders": args.defenders,
            }),
        ),
        (
            "/adventures",
            json!({ "kind": "bandit_raid", "town": args.town, "size": 8 }),
        ),
        (
            "/raids",
            json!({
                "town": args.town,
                "size": args.size,
                "defenders": args.defenders,
            }),
        ),
    ] {
        match post_json(&client, &base, path, &auth, &body).await {
            Ok((status, text)) => {
                log.line(format!("POST {path} {status} {text}"));
                if status == 401 || status == 413 || status == 429 {
                    log.flush();
                    return ExitCode::from(1);
                }
            }
            Err(err) => {
                log.line(format!("POST {path} failed: {err}"));
                log.flush();
                return ExitCode::from(1);
            }
        }
    }

    let bad = post_json(
        &client,
        &base,
        "/attacks",
        &auth,
        &json!({ "kingdom": "pillager", "town": "0,0" }),
    )
    .await
    .map_or(0, |(s, _)| s);
    log.line(format!("POST /attacks invalid kingdom {bad}"));
    if bad != 400 {
        log.line("expected 400 for pillager kingdom");
        log.flush();
        return ExitCode::from(1);
    }

    if let Some(state) = hook_state {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        while tokio::time::Instant::now() < deadline {
            if state.ok.load(Ordering::Relaxed) {
                if let Some(body) = state.body.lock().await.as_ref() {
                    log.line(format!("webhook {body}"));
                }
                log.line("webhook HMAC verified (event in → action out)");
                log.flush();
                return ExitCode::SUCCESS;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if args.self_test {
            log.line("self-test: signed webhook did not arrive");
            log.flush();
            return ExitCode::from(1);
        }
        log.line("no signed webhook arrived (set KINGDOMS_HTTP_WEBHOOK to this --listen URL)");
        log.flush();
        return ExitCode::from(1);
    }

    log.flush();
    ExitCode::SUCCESS
}
