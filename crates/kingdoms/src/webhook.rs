//! Bounded outbound webhook. Enqueue is try-send only so a director tick
//! never waits on HTTP, a full queue, or a lock held across `.await`.
//! Encode and HMAC-SHA256 run on the worker, not Simulation-0.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

/// Header on every outbound POST.
pub const SIG_HEADER: &str = "x-kingdoms-signature";
/// Jobs the tick may have outstanding. Further events drop.
pub const QUEUE_CAP: usize = 256;
/// Attempts including the first send.
pub const RETRIES: u32 = 4;
/// Per-attempt HTTP timeout.
pub const TIMEOUT: Duration = Duration::from_millis(2_000);
/// First retry delay; doubles each attempt.
pub const BACKOFF_START: Duration = Duration::from_millis(50);

#[derive(Clone, Debug)]
pub struct Job {
    pub name: String,
    pub payload: Value,
}

/// Try-send queue plus drop counter. The tick holds this; the worker owns `rx`.
pub struct WebhookQueue {
    tx: mpsc::Sender<Job>,
    dropped: AtomicU64,
    enqueued: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WebhookStats {
    pub enqueued: u64,
    pub dropped: u64,
    pub sent: u64,
    pub failed: u64,
    pub retried: u64,
}

static QUEUE: OnceLock<Mutex<Option<mpsc::Sender<Job>>>> = OnceLock::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);
static ENQUEUED: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static RETRIED: AtomicU64 = AtomicU64::new(0);

fn queue_slot() -> &'static Mutex<Option<mpsc::Sender<Job>>> {
    QUEUE.get_or_init(|| Mutex::new(None))
}

fn lock_tx() -> std::sync::MutexGuard<'static, Option<mpsc::Sender<Job>>> {
    queue_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// HMAC-SHA256 hex of `body` with `secret`.
#[must_use]
pub fn sign_body(secret: &str, body: &[u8]) -> String {
    // HMAC-SHA256 accepts any key length, including empty.
    #[expect(clippy::unwrap_used, reason = "HmacSha256::new_from_slice cannot fail")]
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// Header value for outbound webhooks (`sha256=<hex>`).
#[must_use]
pub fn signature_header(secret: &str, body: &[u8]) -> String {
    format!("sha256={}", sign_body(secret, body))
}

/// Constant-time check of `X-Kingdoms-Signature` against `body`.
#[must_use]
pub fn verify_signature(secret: &str, body: &[u8], header: &str) -> bool {
    let got = header
        .strip_prefix("sha256=")
        .or_else(|| header.strip_prefix("SHA256="))
        .unwrap_or(header)
        .trim();
    let want = sign_body(secret, body);
    if got.is_empty() || got.len() != want.len() {
        return false;
    }
    got.as_bytes().ct_eq(want.as_bytes()).into()
}

impl WebhookQueue {
    /// Bounded channel. Keep `rx` so `try_push` can fill then drop, never block.
    #[must_use]
    pub fn bounded(cap: usize) -> (Self, mpsc::Receiver<Job>) {
        let (tx, rx) = mpsc::channel(cap.max(1));
        (
            Self {
                tx,
                dropped: AtomicU64::new(0),
                enqueued: AtomicU64::new(0),
            },
            rx,
        )
    }

    /// Non-blocking push. Returns false when the queue is full or closed.
    pub fn try_push(&self, job: Job) -> bool {
        match self.tx.try_send(job) {
            Ok(()) => {
                self.enqueued.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn enqueued(&self) -> u64 {
        self.enqueued.load(Ordering::Relaxed)
    }
}

/// Snapshot of process-wide webhook counters.
#[must_use]
pub fn stats() -> WebhookStats {
    WebhookStats {
        enqueued: ENQUEUED.load(Ordering::Relaxed),
        dropped: DROPPED.load(Ordering::Relaxed),
        sent: SENT.load(Ordering::Relaxed),
        failed: FAILED.load(Ordering::Relaxed),
        retried: RETRIED.load(Ordering::Relaxed),
    }
}

/// Start (or replace) the worker that POSTs to `url`. Safe to call once from
/// `spawn_if_enabled`; tests may call it again with a new URL.
pub fn start_worker(url: String, secret: String) {
    let (tx, rx) = mpsc::channel(QUEUE_CAP);
    *lock_tx() = Some(tx);
    tokio::spawn(worker(url, secret, rx));
}

/// Stamp `event`, `id`, and `ts` so a director can reject replays.
/// Existing keys are left alone so tests can pin a body.
#[must_use]
pub fn stamp_envelope(name: &str, payload: Value) -> Value {
    let mut obj = match payload {
        Value::Object(map) => map,
        other => {
            let mut map = serde_json::Map::new();
            map.insert("payload".into(), other);
            map
        }
    };
    obj.entry("event".to_owned())
        .or_insert_with(|| Value::String(name.to_owned()));
    obj.entry("id".to_owned())
        .or_insert_with(|| Value::String(Uuid::new_v4().to_string()));
    obj.entry("ts".to_owned()).or_insert_with(|| {
        json!(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
        )
    });
    Value::Object(obj)
}

/// Try-send a payload. Encode and HMAC happen on the worker, not the tick.
pub fn enqueue_event(name: &str, payload: Value) {
    enqueue_job(Job {
        name: name.to_owned(),
        payload: stamp_envelope(name, payload),
    });
}

fn enqueue_job(job: Job) {
    let tx = lock_tx().clone();
    let Some(tx) = tx else {
        return;
    };
    match tx.try_send(job) {
        Ok(()) => {
            ENQUEUED.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            tracing::warn!("kingdoms webhook queue full; dropped event");
        }
    }
}

fn retryable_status(code: u16) -> bool {
    code == 429 || (500..600).contains(&code)
}

/// Install the rustls ring provider. `reqwest` with `rustls-no-provider` needs this
/// before any `Client` is built (tests and the mock director included).
pub fn install_crypto() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

async fn worker(url: String, secret: String, mut rx: mpsc::Receiver<Job>) {
    install_crypto();
    let client = match reqwest::Client::builder()
        .timeout(TIMEOUT)
        .pool_max_idle_per_host(0)
        .tcp_nodelay(true)
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(%err, "kingdoms webhook client failed");
            return;
        }
    };
    while let Some(job) = rx.recv().await {
        let body = match serde_json::to_vec(&job.payload) {
            Ok(b) => b,
            Err(err) => {
                tracing::warn!(%err, event = job.name.as_str(), "kingdoms webhook encode failed");
                continue;
            }
        };
        let sig = signature_header(&secret, &body);
        let mut delay = BACKOFF_START;
        let mut ok = false;
        for attempt in 0..RETRIES {
            match client
                .post(&url)
                .header("content-type", "application/json")
                .header(SIG_HEADER, &sig)
                .header(reqwest::header::CONNECTION, "close")
                .body(body.clone())
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    ok = true;
                    break;
                }
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    tracing::warn!(
                        event = job.name.as_str(),
                        status = code,
                        attempt,
                        "kingdoms webhook rejected"
                    );
                    if !retryable_status(code) {
                        break;
                    }
                }
                Err(err) => {
                    tracing::warn!(event = job.name.as_str(), attempt, %err, "kingdoms webhook failed");
                }
            }
            if attempt + 1 < RETRIES {
                RETRIED.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(delay).await;
                delay = delay.saturating_mul(2);
            }
        }
        if ok {
            SENT.fetch_add(1, Ordering::Relaxed);
        } else {
            FAILED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn stamp_envelope_adds_id_ts_and_event() {
        let stamped = stamp_envelope(
            "raid_started",
            serde_json::json!({ "tick": 12, "note": "front" }),
        );
        assert_eq!(stamped["event"], "raid_started");
        assert_eq!(stamped["tick"], 12);
        assert!(stamped["id"].as_str().is_some_and(|s| s.len() >= 8));
        assert!(stamped["ts"].as_u64().is_some_and(|t| t > 0));
        let pinned = stamp_envelope(
            "raid_started",
            serde_json::json!({
                "event": "raid_started",
                "id": "fixed-id",
                "ts": 1,
            }),
        );
        assert_eq!(pinned["id"], "fixed-id");
        assert_eq!(pinned["ts"], 1);
    }

    #[test]
    fn hmac_is_stable_for_known_bytes() {
        let sig = sign_body("secret", b"{\"event\":\"raid_started\"}");
        assert_eq!(sig.len(), 64);
        assert_eq!(sig, sign_body("secret", b"{\"event\":\"raid_started\"}"));
        assert_ne!(sig, sign_body("other", b"{\"event\":\"raid_started\"}"));
    }

    #[test]
    fn webhook_hmac_round_trip_matches_sails_header() {
        let body = br#"{"event":"raid_started","tick":12}"#;
        let header = signature_header("webhook-secret", body);
        assert!(header.starts_with("sha256="));
        assert!(verify_signature("webhook-secret", body, &header));
        assert!(verify_signature(
            "webhook-secret",
            body,
            &header.replace("sha256=", "SHA256=")
        ));
        assert!(!verify_signature("webhook-secret", body, "sha256=deadbeef"));
        assert!(!verify_signature("other", body, &header));
        assert!(!verify_signature(
            "webhook-secret",
            br#"{"event":"town_captured"}"#,
            &header
        ));
    }

    #[test]
    fn enqueue_never_blocks_under_load() {
        let (q, rx) = WebhookQueue::bounded(32);
        let job = Job {
            name: "town_captured".to_owned(),
            payload: serde_json::json!({ "event": "town_captured", "n": 1 }),
        };
        let start = Instant::now();
        let mut dropped = 0u32;
        for _ in 0..20_000 {
            if !q.try_push(job.clone()) {
                dropped += 1;
            }
        }
        let elapsed = start.elapsed();
        drop(rx);
        assert!(
            elapsed.as_millis() < 200,
            "webhook enqueue stalled the tick for {elapsed:?}"
        );
        assert!(dropped > 0, "expected the bounded queue to drop overflow");
        assert_eq!(u64::from(dropped), q.dropped());
        assert_eq!(q.enqueued() + q.dropped(), 20_000);
    }

    async fn bounce(
        axum::extract::State(hits): axum::extract::State<
            std::sync::Arc<std::sync::atomic::AtomicU32>,
        >,
    ) -> axum::http::StatusCode {
        let n = hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if n < 3 {
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        } else {
            axum::http::StatusCode::OK
        }
    }

    #[tokio::test]
    async fn worker_retries_then_delivers() {
        use axum::Router;
        use axum::routing::post;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

        let hits = Arc::new(AtomicU32::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = Router::new()
            .route("/", post(bounce))
            .with_state(Arc::clone(&hits));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        start_worker(format!("http://{addr}/"), "secret".to_owned());
        enqueue_event(
            "town_captured",
            serde_json::json!({ "event": "town_captured", "tick": 1 }),
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if hits.load(AtomicOrdering::SeqCst) >= 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            hits.load(AtomicOrdering::SeqCst) >= 3,
            "worker should retry 5xx until success, hits={}",
            hits.load(AtomicOrdering::SeqCst)
        );
    }

    /// Master's `emit` did `tokio::spawn` from Simulation-0 (`http.rs:937`)
    /// and panicked with no reactor running once webhooks were on.
    #[tokio::test]
    async fn enqueue_from_simulation_thread_does_not_need_reactor() {
        use axum::Router;
        use axum::routing::post;

        async fn sink() -> axum::http::StatusCode {
            axum::http::StatusCode::OK
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, Router::new().route("/", post(sink))).await;
        });
        start_worker(format!("http://{addr}/"), "secret".to_owned());
        let join = std::thread::Builder::new()
            .name("Simulation-0".into())
            .spawn(|| {
                assert!(
                    tokio::runtime::Handle::try_current().is_err(),
                    "simulation thread must not have a Tokio reactor"
                );
                enqueue_event(
                    "raid_started",
                    serde_json::json!({ "event": "raid_started", "tick": 1 }),
                );
            })
            .expect("spawn simulation thread");
        join.join()
            .expect("tick enqueue panicked (tokio::spawn from Simulation-0)");
    }
}
