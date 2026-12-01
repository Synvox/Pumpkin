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
//! ```

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines
)]

use std::env;
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
            "kingdoms-mock-director [--self-test] [--base URL] [--token TOKEN] [--kingdom alder] [--town 0,0] [--size 24] [--defenders 8] [--listen 127.0.0.1:8743] [--secret SECRET] [--log FILE]"
        );
        std::process::exit(0);
    }
    let self_test = args.iter().any(|a| a == "--self-test");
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
        log: arg_value(&args, "--log").map(PathBuf::from),
    })
}

struct HookState {
    secret: String,
    ok: AtomicBool,
    body: Mutex<Option<Value>>,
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
        return (axum::http::StatusCode::UNAUTHORIZED, "bad signature");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    println!("webhook {parsed}");
    *state.body.lock().await = Some(parsed);
    state.ok.store(true, Ordering::Relaxed);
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

    for path in [
        "/war",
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
