//! Optional authenticated HTTP director for an external game director.
//!
//! Off by default. Binds when `KINGDOMS_HTTP_TOKEN` (or `KINGDOMS_DIRECTOR_TOKEN`)
//! is set to at least [`MIN_TOKEN_LEN`] characters. `KINGDOMS_HTTP=1` still
//! turns it on and then requires the same token. Listens on `127.0.0.1:8742`
//! unless `KINGDOMS_HTTP_BIND` says otherwise. Outbound webhooks POST signed
//! JSON through a bounded retry queue (`X-Kingdoms-Signature`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;

use crate::army;
use crate::chat::{self, ShoutKind};
use crate::director::{self, CombatEvent, CombatKind, RaidId};
use crate::raid::{RaidSide, RaidSpec};
use crate::webhook;

pub use crate::webhook::{
    QUEUE_CAP as WEBHOOK_QUEUE_CAP, sign_body, signature_header, verify_signature,
};

const DEFAULT_BIND: &str = "127.0.0.1:8742";
/// Bearer tokens shorter than this refuse to bind.
pub const MIN_TOKEN_LEN: usize = 32;
/// Reject request bodies larger than this (also set as axum's limit).
pub const MAX_BODY: usize = 16 * 1024;
/// Simple sliding-window cap per process.
pub const RATE_PER_SEC: u32 = 20;
/// An HTTP director that has talked to us this recently overrides the war clock.
const DIRECTOR_SEEN_SECS: u64 = 30;
/// Chat / herald name cap.
pub const MAX_NAME: usize = 32;
/// Chat / herald message cap.
pub const MAX_MESSAGE: usize = 256;
/// Town id / cell argument cap.
pub const MAX_TOWN: usize = 64;
/// Adventure raids stay small.
pub const MAX_ADVENTURE: u16 = 24;
const DEFAULT_ADVENTURE: u16 = 8;

static LAST_SEEN_SECS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
struct HttpConfig {
    token: String,
    webhook: Option<String>,
    webhook_secret: String,
}

#[derive(Clone)]
struct AppState {
    token: String,
    limiter: Arc<RateLimit>,
}

/// Sliding-window rate limiter. One bucket for the whole listener.
pub struct RateLimit {
    hits: Mutex<VecDeque<Instant>>,
    per_sec: u32,
}

impl RateLimit {
    #[must_use]
    pub fn new(per_sec: u32) -> Self {
        Self {
            hits: Mutex::new(VecDeque::new()),
            per_sec,
        }
    }

    /// True if this call is under the cap.
    pub fn allow(&self) -> bool {
        let now = Instant::now();
        let mut q = self
            .hits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while q
            .front()
            .is_some_and(|t| now.duration_since(*t).as_secs() >= 1)
        {
            q.pop_front();
        }
        if q.len() as u32 >= self.per_sec {
            return false;
        }
        q.push_back(now);
        true
    }
}

/// True when a token is set, or `KINGDOMS_HTTP` / `KINGDOMS_DIRECTOR_HTTP` is on.
#[must_use]
pub fn enabled() -> bool {
    env_flag("KINGDOMS_HTTP")
        || env_flag("KINGDOMS_DIRECTOR_HTTP")
        || env_nonempty("KINGDOMS_HTTP_TOKEN").is_some()
        || env_nonempty("KINGDOMS_DIRECTOR_TOKEN").is_some()
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Constant-time compare. Different lengths are rejected without leaking the token.
#[must_use]
pub fn token_matches(got: &str, expected: &str) -> bool {
    if got.is_empty() || got.len() != expected.len() {
        return false;
    }
    got.as_bytes().ct_eq(expected.as_bytes()).into()
}

/// True when a token is long enough to bind the HTTP server.
#[must_use]
pub const fn token_is_strong(token: &str) -> bool {
    token.len() >= MIN_TOKEN_LEN
}

fn bad_request(msg: &'static str) -> Response {
    (StatusCode::BAD_REQUEST, msg).into_response()
}

fn is_control(c: char) -> bool {
    c.is_control()
}

/// Non-empty, no control chars, within `max` bytes.
#[must_use]
pub fn valid_text(s: &str, max: usize) -> bool {
    let t = s.trim();
    !t.is_empty() && t.len() <= max && !t.chars().any(is_control)
}

/// Town ids, cells (`0,0`), `here`, or a kingdom name.
#[must_use]
pub fn valid_town(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.len() > MAX_TOWN {
        return false;
    }
    t.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | ',' | '-' | '_'))
}

/// `alder` or `raven` (the kingdoms a director can order to march).
#[must_use]
pub fn parse_kingdom_side(s: &str) -> Option<RaidSide> {
    match s.trim().to_ascii_lowercase().as_str() {
        "alder" => Some(RaidSide::Alder),
        "raven" => Some(RaidSide::Raven),
        _ => None,
    }
}

/// Raid size the HTTP API will accept (1..=400).
#[must_use]
pub fn valid_army_size(n: u16) -> bool {
    (army::MIN_ARMY..=army::MAX_ARMY).contains(&n)
}

/// Quiet enemy town for `kingdom` to attack. Used by the mock director.
#[must_use]
pub fn pick_attack_target(kingdom: &str, towns: &[Value]) -> Option<String> {
    let kingdom = kingdom.trim().to_ascii_lowercase();
    towns.iter().find_map(|t| {
        let id = t.get("id")?.as_str()?;
        let owner = t
            .get("owner")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let raid = t
            .get("raid_active")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if raid || owner == kingdom {
            return None;
        }
        Some(id.to_owned())
    })
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Record that an authenticated HTTP director just talked to us.
pub fn mark_director_seen() {
    LAST_SEEN_SECS.store(unix_secs(), Ordering::Relaxed);
}

/// True when an external HTTP director has used the API recently.
#[must_use]
pub fn external_director_connected() -> bool {
    let last = LAST_SEEN_SECS.load(Ordering::Relaxed);
    if last == 0 {
        return false;
    }
    unix_secs().saturating_sub(last) <= DIRECTOR_SEEN_SECS
}

fn load_config() -> Option<HttpConfig> {
    if !enabled() {
        return None;
    }
    let token =
        env_nonempty("KINGDOMS_HTTP_TOKEN").or_else(|| env_nonempty("KINGDOMS_DIRECTOR_TOKEN"));
    let Some(token) = token else {
        tracing::error!(
            "kingdoms HTTP refused: set KINGDOMS_HTTP_TOKEN to at least {MIN_TOKEN_LEN} characters"
        );
        return None;
    };
    if !token_is_strong(&token) {
        tracing::error!(
            len = token.len(),
            min = MIN_TOKEN_LEN,
            "kingdoms HTTP refused: token shorter than {MIN_TOKEN_LEN} characters"
        );
        return None;
    }
    let webhook = env_nonempty("KINGDOMS_HTTP_WEBHOOK");
    let webhook_secret = env_nonempty("KINGDOMS_HTTP_WEBHOOK_SECRET")
        .or_else(|| env_nonempty("KINGDOMS_HTTP_TOKEN"))
        .unwrap_or_else(|| token.clone());
    Some(HttpConfig {
        token,
        webhook,
        webhook_secret,
    })
}

/// Bind the director HTTP server on the current Tokio runtime, if enabled.
pub fn spawn_if_enabled() {
    let Some(cfg) = load_config() else {
        return;
    };
    let bind = env_nonempty("KINGDOMS_HTTP_BIND").unwrap_or_else(|| DEFAULT_BIND.to_owned());
    let state = AppState {
        token: cfg.token.clone(),
        limiter: Arc::new(RateLimit::new(RATE_PER_SEC)),
    };
    webhook::install_crypto();
    if let Some(url) = cfg.webhook {
        webhook::start_worker(url, cfg.webhook_secret);
    }
    tracing::info!(bind, "kingdoms director HTTP listening");
    tokio::spawn(async move {
        let listener = match TcpListener::bind(&bind).await {
            Ok(l) => l,
            Err(err) => {
                tracing::error!(%err, bind, "kingdoms director HTTP bind failed");
                return;
            }
        };
        let app = router(state);
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!(%err, "kingdoms director HTTP stopped");
        }
    });
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/state", get(get_state))
        .route("/war", get(get_war))
        .route("/war/map", get(get_war_map))
        .route("/kingdoms", get(get_kingdoms))
        .route("/towns", get(get_towns))
        .route("/towns/{id}", get(get_town))
        .route("/sieges", get(get_sieges))
        .route("/army", get(get_army).post(post_army))
        .route("/players", get(get_players))
        .route("/chat", get(get_chat).post(post_chat))
        .route("/attacks", post(post_attack))
        .route("/adventures", post(post_adventure))
        .route("/openapi.yaml", get(get_openapi))
        .route("/lines", get(get_lines).post(post_lines))
        .route("/heroes", get(get_heroes).post(post_heroes))
        .route("/heroes/{kingdom}/shout", post(post_hero_shout))
        .route("/raids", post(post_raid))
        .route("/raids/{id}/stop", post(stop_raid))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(state)
}

/// Router used by tests and `kingdoms-mock-director --self-test`.
pub fn director_router(token: String, rate: u32) -> Router {
    router(AppState {
        token,
        limiter: Arc::new(RateLimit::new(rate)),
    })
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, "missing or invalid bearer token").into_response()
}

fn too_large() -> Response {
    (StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response()
}

fn too_many() -> Response {
    (StatusCode::TOO_MANY_REQUESTS, "rate limited").into_response()
}

fn json_ok(value: Value) -> Response {
    (
        StatusCode::OK,
        [("content-type", "application/json")],
        value.to_string(),
    )
        .into_response()
}

fn check_auth(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .is_some_and(|got| token_matches(got, token))
}

/// Shared gate: rate limit, body size, then bearer token.
fn gate(headers: &HeaderMap, state: &AppState, body_len: usize) -> Option<Response> {
    if !state.limiter.allow() {
        return Some(too_many());
    }
    if body_len > MAX_BODY {
        return Some(too_large());
    }
    if !check_auth(headers, &state.token) {
        return Some(unauthorized());
    }
    mark_director_seen();
    None
}

async fn get_state(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate(&headers, &state, 0) {
        return err;
    }
    json_ok(director_state())
}

/// Observational: auth + rate limit, but does not pause the war clock.
fn gate_observe(headers: &HeaderMap, state: &AppState) -> Option<Response> {
    if !state.limiter.allow() {
        return Some(too_many());
    }
    if !check_auth(headers, &state.token) {
        return Some(unauthorized());
    }
    None
}

async fn get_war(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(war_json())
}

/// Compact observational snapshot for the Sails war map. Does not pause the clock.
async fn get_war_map(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(war_map_json())
}

async fn get_kingdoms(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(kingdoms_json())
}

async fn get_towns(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(json!({ "towns": war_json()["towns"].clone() }))
}

async fn get_sieges(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    let towns = war_json()
        .get("towns")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let sieges: Vec<Value> = towns
        .into_iter()
        .filter(|t| {
            t.get("raid_active")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .collect();
    json_ok(json!({ "sieges": sieges }))
}

async fn get_players(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(json!({ "players": director_state()["players"].clone() }))
}

async fn get_chat(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(json!({
        "chat": chat::recent().into_iter().map(|l| json!({
            "at": l.at,
            "name": l.name,
            "message": l.message,
            "kind": l.kind,
        })).collect::<Vec<_>>(),
    }))
}

async fn get_army(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(army_json())
}

async fn get_openapi(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    (
        StatusCode::OK,
        [("content-type", "application/yaml")],
        include_str!("../openapi.yaml"),
    )
        .into_response()
}

async fn get_lines(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(json!({ "lines": chat::all_lines() }))
}

#[derive(Deserialize)]
struct LineBody {
    event: String,
    #[serde(default)]
    text: String,
}

async fn post_lines(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    if body.len() > MAX_BODY {
        return too_large();
    }
    let body: LineBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    let Some(kind) = ShoutKind::parse(&body.event) else {
        return (
            StatusCode::BAD_REQUEST,
            "event must be gate_breached, rally, retreat, victory, charge, hold, or fallen",
        )
            .into_response();
    };
    chat::set_line(kind, &body.text);
    json_ok(json!({
        "ok": true,
        "event": kind.as_str(),
        "text": chat::line(kind),
    }))
}

fn hero_json(hero: &director::Hero) -> Value {
    json!({
        "kingdom": hero.kingdom,
        "name": hero.name,
        "title": hero.title,
        "line": hero.line,
    })
}

async fn get_heroes(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    json_ok(json!({
        "heroes": director::all_heroes().iter().map(hero_json).collect::<Vec<_>>(),
    }))
}

#[derive(Deserialize)]
struct HeroBody {
    kingdom: String,
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    line: String,
    #[serde(default)]
    text: String,
}

async fn post_heroes(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(err) = gate_observe(&headers, &state) {
        return err;
    }
    if body.len() > MAX_BODY {
        return too_large();
    }
    let body: HeroBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    if body.kingdom.trim().is_empty() || body.name.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "kingdom and name are required").into_response();
    }
    let line = if body.line.trim().is_empty() {
        body.text.as_str()
    } else {
        body.line.as_str()
    };
    let hero = director::set_hero(&body.kingdom, &body.name, &body.title, line);
    json_ok(hero_json(&hero))
}

#[derive(Deserialize)]
struct HeroShoutBody {
    #[serde(default)]
    text: String,
    #[serde(default)]
    message: String,
}

async fn post_hero_shout(
    State(state): State<AppState>,
    Path(kingdom): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(err) = gate(&headers, &state, body.len()) {
        return err;
    }
    let body: HeroShoutBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    let text = if body.text.trim().is_empty() {
        body.message.as_str()
    } else {
        body.text.as_str()
    };
    match director::shout_hero(&kingdom, text) {
        Ok(hero) => json_ok(json!({ "ok": true, "hero": hero_json(&hero) })),
        Err(err) => (StatusCode::NOT_FOUND, err).into_response(),
    }
}

async fn get_town(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(err) = gate(&headers, &state, 0) {
        return err;
    }
    director::battle_state(&id).map_or_else(
        || (StatusCode::NOT_FOUND, format!("unknown town {id}")).into_response(),
        |b| json_ok(battle_json(&b)),
    )
}

#[derive(Deserialize)]
struct RaidBody {
    town: String,
    #[serde(default = "default_size")]
    size: u16,
    #[serde(default)]
    defenders: u16,
    #[serde(default)]
    side: RaidSide,
    /// Source camp id; currently unused (raids spawn from the town's hinterland camp).
    #[serde(default)]
    #[expect(dead_code, reason = "reserved for a later camp picker")]
    camp: Option<String>,
}

const fn default_size() -> u16 {
    24
}

async fn post_raid(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(err) = gate(&headers, &state, body.len()) {
        return err;
    }
    let body: RaidBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    let worlds = director::lock().attached_worlds();
    let Some(world) = worlds.into_iter().next() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "no world").into_response();
    };
    let pos = Vector3::new(0.0, 64.0, 0.0);
    let Some(town_id) = director::resolve_town_id(&world, pos, &body.town) else {
        return (
            StatusCode::BAD_REQUEST,
            format!("unknown town {}", body.town),
        )
            .into_response();
    };
    if !valid_town(&body.town) {
        return bad_request("town must be a cell, town id, here, or kingdom name");
    }
    if !valid_army_size(body.size) {
        return bad_request("size must be 1..=400");
    }
    if body.defenders > army::MAX_ARMY {
        return bad_request("defenders must be 0..=400");
    }
    let spec = RaidSpec::new(body.size)
        .with_extra_defenders(body.defenders)
        .with_side(body.side);
    match director::start_raid(&world, &town_id, spec) {
        Ok(id) => json_ok(json!({
            "id": id.0,
            "town": town_id,
            "size": spec.raiders,
            "side": spec.side,
        })),
        Err(err) => raid_start_error(err),
    }
}

async fn stop_raid(
    State(state): State<AppState>,
    Path(id): Path<u32>,
    headers: HeaderMap,
) -> Response {
    if let Some(err) = gate(&headers, &state, 0) {
        return err;
    }
    let n = director::stop_raid_by_id(RaidId(id));
    json_ok(json!({ "stopped": n, "id": id }))
}

#[derive(Deserialize)]
struct ChatBody {
    name: String,
    message: String,
}

async fn post_chat(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(err) = gate(&headers, &state, body.len()) {
        return err;
    }
    let body: ChatBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    if !valid_text(&body.name, MAX_NAME) {
        return bad_request("name must be 1..=32 printable characters");
    }
    if !valid_text(&body.message, MAX_MESSAGE) {
        return bad_request("message must be 1..=256 printable characters");
    }
    let name = body.name.trim();
    let message = body.message.trim();
    chat::record(name, message, "herald");
    let text = TextComponent::text(format!("[{name}] {message}"));
    let worlds = director::lock().attached_worlds();
    for world in worlds {
        world.broadcast_system_message(&text, false);
    }
    tracing::info!(npc = %name, "kingdoms director chat");
    json_ok(json!({ "ok": true, "name": name, "message": message }))
}

#[derive(Deserialize)]
struct ArmyBody {
    size: u16,
    #[serde(default)]
    defenders: Option<u16>,
}

async fn post_army(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(err) = gate(&headers, &state, body.len()) {
        return err;
    }
    let body: ArmyBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    if !valid_army_size(body.size) {
        return bad_request("size must be 1..=400");
    }
    if body.defenders.is_some_and(|d| d > army::MAX_ARMY) {
        return bad_request("defenders must be 0..=400");
    }
    let line = director::set_army_size(body.size, body.defenders);
    json_ok(json!({
        "ok": true,
        "message": line,
        "army": army_json(),
    }))
}

#[derive(Deserialize)]
struct AttackBody {
    kingdom: String,
    town: String,
    #[serde(default)]
    size: Option<u16>,
    #[serde(default)]
    defenders: Option<u16>,
}

async fn post_attack(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(err) = gate(&headers, &state, body.len()) {
        return err;
    }
    let body: AttackBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    let Some(side) = parse_kingdom_side(&body.kingdom) else {
        return bad_request("kingdom must be alder or raven");
    };
    if !valid_town(&body.town) {
        return bad_request("town must be a cell, town id, here, or kingdom name");
    }
    let size = body.size.unwrap_or_else(army::army_size);
    if !valid_army_size(size) {
        return bad_request("size must be 1..=400");
    }
    let defenders = body.defenders.unwrap_or_else(army::army_defenders);
    if defenders > army::MAX_ARMY {
        return bad_request("defenders must be 0..=400");
    }
    let town = body.town;
    blocking_raid(move || launch_raid(&town, size, defenders, side)).await
}

#[derive(Deserialize)]
struct AdventureBody {
    kind: String,
    town: String,
    #[serde(default)]
    size: Option<u16>,
}

async fn post_adventure(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(err) = gate(&headers, &state, body.len()) {
        return err;
    }
    let body: AdventureBody = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(err) => {
            return (StatusCode::BAD_REQUEST, format!("invalid json: {err}")).into_response();
        }
    };
    match body.kind.trim().to_ascii_lowercase().as_str() {
        "bandit_raid" | "road_raid" | "bandit" => {}
        _ => return bad_request("kind must be bandit_raid or road_raid"),
    }
    if !valid_town(&body.town) {
        return bad_request("town must be a cell, town id, here, or kingdom name");
    }
    let size = body.size.unwrap_or(DEFAULT_ADVENTURE);
    if !(army::MIN_ARMY..=MAX_ADVENTURE).contains(&size) {
        return bad_request("size must be 1..=24 for an adventure");
    }
    if capital_siege_active() {
        return (
            StatusCode::CONFLICT,
            "capital siege in progress; adventure deferred",
        )
            .into_response();
    }
    if town_is_capital(&body.town) {
        return (StatusCode::CONFLICT, "adventures cannot target the capital").into_response();
    }
    let town = body.town;
    blocking_raid(move || launch_raid(&town, size, 0, RaidSide::Pillager)).await
}

fn town_is_capital(town: &str) -> bool {
    let t = town.trim();
    if t == "0,0" || t == "0:0" {
        return true;
    }
    director::parse_town_id(t).is_some_and(|(_, cx, cz)| cx == 0 && cz == 0)
}

fn capital_siege_active() -> bool {
    director::war_front().towns.iter().any(|t| {
        t.raid_active
            && director::parse_town_id(&t.id).is_some_and(|(_, cx, cz)| cx == 0 && cz == 0)
    })
}

async fn blocking_raid(work: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| {
        (StatusCode::INTERNAL_SERVER_ERROR, "raid worker cancelled").into_response()
    })
}

fn launch_raid(town: &str, size: u16, defenders: u16, side: RaidSide) -> Response {
    let worlds = director::lock().attached_worlds();
    let Some(world) = worlds.into_iter().next() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "no world").into_response();
    };
    let pos = Vector3::new(0.0, 64.0, 0.0);
    let Some(town_id) = director::resolve_town_id(&world, pos, town) else {
        return (StatusCode::BAD_REQUEST, format!("unknown town {town}")).into_response();
    };
    if let Some(battle) = director::battle_state(&town_id)
        && side.is_kingdom_army()
        && battle.owner.eq_ignore_ascii_case(side.as_str())
    {
        return (
            StatusCode::CONFLICT,
            format!("{town_id} is already held by {}", battle.owner),
        )
            .into_response();
    }
    director::kick_prepare_town_plan(world.level.seed.0, &town_id);
    let spec = RaidSpec::new(size)
        .with_extra_defenders(defenders)
        .with_side(side);
    match director::start_raid(&world, &town_id, spec) {
        Ok(id) => json_ok(json!({
            "id": id.0,
            "town": town_id,
            "size": spec.raiders,
            "side": spec.side,
        })),
        Err(err) => raid_start_error(err),
    }
}

/// 409 is "raid already running / already held". Plan warmup is retryable.
fn raid_start_error(err: String) -> Response {
    if err.contains("plan not ready") {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            [(axum::http::header::RETRY_AFTER, "2")],
            err,
        )
            .into_response()
    } else {
        (StatusCode::CONFLICT, err).into_response()
    }
}

fn insert_siege_tactics(
    value: &mut Value,
    approach: &str,
    gate_state: &str,
    gate_hp: u32,
    ladders_placed: u32,
    ladders_toppled: u32,
    ram_hits: u32,
    gate_breaks: u32,
    gate_repairs: u32,
) {
    let Some(map) = value.as_object_mut() else {
        return;
    };
    map.insert("approach".into(), json!(approach));
    map.insert("gate_state".into(), json!(gate_state));
    map.insert("gate_hp".into(), json!(gate_hp));
    map.insert("ladders_placed".into(), json!(ladders_placed));
    map.insert("ladders_toppled".into(), json!(ladders_toppled));
    map.insert("ram_hits".into(), json!(ram_hits));
    map.insert("gate_breaks".into(), json!(gate_breaks));
    map.insert("gate_repairs".into(), json!(gate_repairs));
}

fn battle_json(b: &director::BattleState) -> Value {
    let mut value = json!({
        "id": b.town_id,
        "kingdom": b.kingdom,
        "owner": b.owner,
        "alarm": b.alarm,
        "raid_active": b.raid_active,
        "wave": b.wave,
        "waves": b.waves,
        "defenders_alive": b.defenders_alive,
        "raiders_alive": b.raiders_alive,
        "defenders_killed": b.defenders_killed,
        "raiders_killed": b.raiders_killed,
        "threatened_gate": b.threatened_gate,
        "gate_breached": b.gate_breached,
        "occupy_hold": b.occupy_hold,
        "occupy_need": b.occupy_need,
        "hold_ticks": b.hold_ticks,
        "occupy_ticks": b.occupy_ticks,
        "retake_hold": b.retake_hold,
        "ram_hp": b.ram_hp,
        "repair_until": b.repair_until,
        "repair_queued": b.repair_queued,
        "repair_placed": b.repair_placed,
        "repair_pct": b.repair_pct,
        "repair_started": b.repair_started,
        "flag": { "x": b.flag.0, "z": b.flag.1 },
        "flag_status": b.flag_status,
        "flag_paused": b.flag_paused,
        "flag_attackers": b.flag_attackers,
        "flag_defenders": b.flag_defenders,
        "morale": b.morale,
        "bounty": b.bounty,
        "cutoff": b.cutoff,
        "explosions": b.explosions,
        "sappers_planted": b.sappers_planted,
        "sappers_detonated": b.sappers_detonated,
        "blast_destroyed": b.blast_destroyed,
        "blast_queued": b.blast_queued,
    });
    insert_siege_tactics(
        &mut value,
        &b.approach,
        &b.gate_state,
        b.gate_hp,
        b.ladders_placed,
        b.ladders_toppled,
        b.ram_hits,
        b.gate_breaks,
        b.gate_repairs,
    );
    value
}

fn xz_i(x: i32, z: i32) -> Value {
    json!({ "x": x, "z": z })
}

fn xz_f(x: f64, z: f64) -> Value {
    json!({ "x": x, "z": z })
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn town_line_json(t: &director::WarTownLine) -> Value {
    let mut town = json!({
        "id": t.id,
        "kingdom": t.kingdom,
        "owner": t.owner,
        "alarm": t.alarm,
        "raid_active": t.raid_active,
        "gate_breached": t.gate_breached,
        "keep": xz_i(t.keep.0, t.keep.1),
        "gate": t.gate.map(|(x, z)| xz_i(x, z)),
        "gates": t.gates.iter().map(|g| json!({
            "kind": g.kind,
            "x": g.x,
            "z": g.z,
        })).collect::<Vec<_>>(),
        "camp": t.camp.map(|(x, z)| xz_i(x, z)),
        "column": t.column.map(|(x, z)| xz_f(x, z)),
        "occupy_hold": t.occupy_hold,
        "occupy_need": t.occupy_need,
        "garrison": t.garrison,
        "defenders": t.defenders,
        "defenders_alive": t.defenders_alive,
        "army": t.army,
        "raiders": t.raiders,
        "defenders_killed": t.defenders_killed,
        "raiders_killed": t.raiders_killed,
        "raid_side": t.raid_side,
        "repair_until": t.repair_until,
        "repair_queued": t.repair_queued,
        "repair_placed": t.repair_placed,
        "repair_pct": t.repair_pct,
        "repair_started": t.repair_started,
        "live": t.live,
        "flag": xz_i(t.flag.0, t.flag.1),
        "flag_status": t.flag_status,
        "flag_paused": t.flag_paused,
        "flag_attackers": t.flag_attackers,
        "flag_defenders": t.flag_defenders,
        "morale": t.morale,
        "bounty": t.bounty,
        "cutoff": t.cutoff,
        "explosions": t.explosions,
        "sappers_planted": t.sappers_planted,
        "sappers_detonated": t.sappers_detonated,
        "blast_destroyed": t.blast_destroyed,
        "blast_queued": t.blast_queued,
    });
    if let Some(map) = town.as_object_mut() {
        map.insert("hold_ticks".into(), json!(t.hold_ticks));
        map.insert("occupy_ticks".into(), json!(t.occupy_ticks));
        map.insert("retake_hold".into(), json!(t.retake_hold));
    }
    insert_siege_tactics(
        &mut town,
        &t.approach,
        &t.gate_state,
        t.gate_hp,
        t.ladders_placed,
        t.ladders_toppled,
        t.ram_hits,
        t.gate_breaks,
        t.gate_repairs,
    );
    town
}

fn raid_line_json(t: &director::WarTownLine) -> Value {
    json!({
        "town": t.id,
        "camp": t.camp.map(|(x, z)| xz_i(x, z)),
        "column": t.column.map(|(x, z)| xz_f(x, z)),
        "target": t.gate.map_or_else(|| xz_i(t.keep.0, t.keep.1), |(x, z)| xz_i(x, z)),
        "raiders": t.raiders,
        "army": t.army,
        "defenders": t.defenders,
        "defenders_alive": t.defenders_alive,
        "garrison": t.garrison,
        "mustering": t.raid_active && !t.live,
        "raiders_killed": t.raiders_killed,
        "defenders_killed": t.defenders_killed,
        "gate_breached": t.gate_breached,
        "raid_side": t.raid_side,
        "live": t.live,
        "occupy_hold": t.occupy_hold,
        "occupy_need": t.occupy_need,
        "hold_ticks": t.hold_ticks,
        "occupy_ticks": t.occupy_ticks,
        "retake_hold": t.retake_hold,
    })
}

fn war_json() -> Value {
    let front = director::war_front();
    json!({
        "tick": front.tick,
        "hold_ticks": crate::siege::hold_ticks(),
        "occupy_ticks": crate::siege::hold_ticks(),
        "scores": front.scores,
        "clock": {
            "enabled": front.clock_enabled,
            "period": front.clock_period,
            "overridden": front.clock_overridden,
            "last_tick": front.last_clock_tick,
        },
        "next_raid_id": front.next_raid_id,
        "towns": front.towns.iter().map(town_line_json).collect::<Vec<_>>(),
        "fronts": front.fronts,
        "heroes": director::all_heroes().iter().map(hero_json).collect::<Vec<_>>(),
        "webhook": webhook_json(),
    })
}

/// Compact front-line snapshot. Observational; built from the same `war_front`
/// cache as `GET /war` (no extra world reads, nothing invented).
fn war_map_json() -> Value {
    let front = director::war_front();
    let raids: Vec<Value> = front
        .towns
        .iter()
        .filter(|t| t.raid_active)
        .map(raid_line_json)
        .collect();
    json!({
        "tick": front.tick,
        "as_of_ms": unix_millis(),
        "hold_ticks": crate::siege::hold_ticks(),
        "occupy_ticks": crate::siege::hold_ticks(),
        "scores": front.scores,
        "clock": {
            "enabled": front.clock_enabled,
            "period": front.clock_period,
            "overridden": front.clock_overridden,
            "last_tick": front.last_clock_tick,
        },
        "towns": front.towns.iter().map(|t| json!({
            "id": t.id,
            "kingdom": t.kingdom,
            "owner": t.owner,
            "alarm": t.alarm,
            "keep": xz_i(t.keep.0, t.keep.1),
            "gates": t.gates.iter().map(|g| json!({
                "kind": g.kind,
                "x": g.x,
                "z": g.z,
            })).collect::<Vec<_>>(),
            "flag": xz_i(t.flag.0, t.flag.1),
            "garrison": t.garrison,
            "defenders": t.defenders,
            "defenders_alive": t.defenders_alive,
            "occupy_hold": t.occupy_hold,
            "occupy_need": t.occupy_need,
            "hold_ticks": t.hold_ticks,
            "occupy_ticks": t.occupy_ticks,
            "retake_hold": t.retake_hold,
            "raid_active": t.raid_active,
            "live": t.live,
        })).collect::<Vec<_>>(),
        "raids": raids,
        "webhook": webhook_json(),
    })
}

fn webhook_json() -> Value {
    let s = webhook::stats();
    json!({
        "enqueued": s.enqueued,
        "dropped": s.dropped,
        "sent": s.sent,
        "failed": s.failed,
        "retried": s.retried,
        "queue_cap": WEBHOOK_QUEUE_CAP,
    })
}

fn director_state() -> Value {
    let dir = director::lock();
    let tick = dir.tick;
    let battles = dir.all_battles();
    let towns: Vec<Value> = battles.iter().map(battle_json).collect();
    let repair_queued: u32 = battles.iter().map(|b| b.repair_queued).sum();
    let repair_placed: u32 = battles.iter().map(|b| b.repair_placed).sum();
    let repairing = battles.iter().filter(|b| b.repair_until > tick).count();
    let mut players = Vec::new();
    for world in dir.attached_worlds() {
        for p in world.players.load().iter() {
            let pos = p.living_entity.entity.pos.load();
            let uuid = p.gameprofile.id.to_string();
            let kingdom = dir.player_kingdom(&uuid).map(|k| k.as_str().to_owned());
            let stats = dir.player_stats_for(&uuid);
            let enlist = stats.rank().enlist();
            players.push(json!({
                "name": p.gameprofile.name,
                "uuid": uuid,
                "kingdom": kingdom,
                "rank": enlist.as_str(),
                "kit": enlist.kit_name(),
                "renown": stats.renown(),
                "kills": stats.kills,
                "captures": stats.captures,
                "defenses": stats.defenses,
                "bounties": stats.bounties,
                "rally_cap": enlist.rally_cap(),
                "x": pos.x,
                "y": pos.y,
                "z": pos.z,
            }));
        }
    }
    let defenders: u32 = towns
        .iter()
        .filter_map(|t| t.get("defenders_alive").and_then(Value::as_u64))
        .sum::<u64>() as u32;
    let raiders: u32 = towns
        .iter()
        .filter_map(|t| t.get("raiders_alive").and_then(Value::as_u64))
        .sum::<u64>() as u32;
    let squads: Vec<Value> = dir
        .squad_states()
        .into_iter()
        .map(|s| {
            json!({
                "uuid": s.uuid,
                "name": s.name,
                "kingdom": s.kingdom,
                "order": s.order,
                "size": s.size,
                "hold": { "x": s.hold.0, "y": s.hold.1, "z": s.hold.2 },
                "x": s.x,
                "y": s.y,
                "z": s.z,
                "target": s.target,
                "cap": s.cap,
            })
        })
        .collect();
    let enlisted: Vec<Value> = dir
        .enlisted_states()
        .into_iter()
        .map(|e| {
            json!({
                "uuid": e.uuid,
                "kingdom": e.kingdom,
                "rank": e.rank,
                "kit": e.kit,
                "renown": e.renown,
                "kills": e.kills,
                "captures": e.captures,
                "defenses": e.defenses,
                "bounties": e.bounties,
                "rally_cap": e.rally_cap,
            })
        })
        .collect();
    let bounties: Vec<Value> = dir
        .all_battles()
        .into_iter()
        .filter_map(|b| {
            b.bounty.map(|kind| {
                json!({
                    "town": b.town_id,
                    "kind": kind,
                    "morale": b.morale,
                })
            })
        })
        .collect();
    let morale: Vec<Value> = dir
        .morale_states()
        .into_iter()
        .map(|m| {
            json!({
                "kingdom": m.kingdom,
                "recruitment": m.recruitment,
                "desertion": m.desertion,
                "lost_towns": m.lost_towns,
                "shock_until": m.shock_until,
                "holds_capital": m.holds_capital,
            })
        })
        .collect();
    let skip = dir.events.len().saturating_sub(64);
    let events: Vec<Value> = dir
        .events
        .iter()
        .skip(skip)
        .map(|e| {
            json!({
                "tick": e.tick,
                "kind": e.kind.as_str(),
                "actor": e.actor,
                "other": e.other,
                "x": e.x,
                "z": e.z,
                "note": e.note,
            })
        })
        .collect();
    let supply: Vec<Value> = dir
        .supply_states()
        .into_iter()
        .map(|s| {
            json!({
                "from": s.from,
                "to": s.to,
                "kingdom": s.kingdom,
                "x": s.x,
                "z": s.z,
            })
        })
        .collect();
    json!({
        "tick": tick,
        "towns": towns,
        "players": players,
        "enlisted": enlisted,
        "bounties": bounties,
        "squads": squads,
        "morale": morale,
        "events": events,
        "supply": supply,
        "repair": {
            "queued": repair_queued,
            "placed": repair_placed,
            "towns": repairing,
        },
        "troops": { "defenders": defenders, "raiders": raiders },
        "war_clock": !external_director_connected(),
        "webhook": webhook_json(),
        "army": army_json(),
    })
}

fn army_json() -> Value {
    json!({
        "size": army::army_size(),
        "defenders": army::army_defenders(),
        "live_budget": army::live_budget(),
        "spawn_batch": army::spawn_batch(),
        "overridden": army::army_overridden(),
    })
}

fn kingdoms_json() -> Value {
    let front = director::war_front();
    let mut rows: Vec<Value> = ["alder", "raven", "pillager"]
        .into_iter()
        .map(|id| {
            let towns: Vec<&director::WarTownLine> =
                front.towns.iter().filter(|t| t.owner == id).collect();
            let garrison: u32 = towns.iter().map(|t| t.defenders).sum();
            json!({
                "id": id,
                "score": front.scores.get(id).copied().unwrap_or(0),
                "towns": towns.len(),
                "garrison": garrison,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .cmp(&b.get("id").and_then(Value::as_str))
    });
    json!({ "kingdoms": rows })
}

fn webhook_name(kind: CombatKind) -> Option<&'static str> {
    match kind {
        CombatKind::RaidStart => Some("raid_started"),
        CombatKind::Breach => Some("gate_breached"),
        CombatKind::Capture => Some("town_captured"),
        CombatKind::Retake => Some("town_captured"),
        CombatKind::RamDestroyed => Some("ram_destroyed"),
        CombatKind::TrebuchetDestroyed => Some("trebuchet_destroyed"),
        CombatKind::Rout => Some("rout"),
        CombatKind::WarClock => Some("war_clock"),
        CombatKind::Alarm => Some("town_alarm"),
        CombatKind::Trebuchet => Some("trebuchet_fired"),
        CombatKind::LaddersRaised => Some("ladders_raised"),
        CombatKind::Portcullis => Some("portcullis_dropped"),
        CombatKind::CaptureStarted => Some("capture_started"),
        CombatKind::CaptureProgress => Some("capture_progress"),
        CombatKind::CapturePaused => Some("capture_paused"),
        CombatKind::FlagChanged => Some("flag_changed"),
        CombatKind::Bounty => Some("bounty"),
        CombatKind::RaidStop => Some("raid_stopped"),
        CombatKind::RankUp => Some("rank_up"),
        CombatKind::SupplyAmbush => Some("supply_ambush"),
        CombatKind::SupplyArrived => Some("supply_arrived"),
        CombatKind::RepairStarted => Some("repair_started"),
        CombatKind::RepairProgress => Some("repair_progress"),
        CombatKind::RepairFinished => Some("repair_finished"),
        CombatKind::Explosion => Some("explosion"),
        CombatKind::SapperPlanted => Some("sapper_planted"),
        CombatKind::SapperDetonated => Some("sapper_detonated"),
        CombatKind::LadderPlaced => Some("ladder_placed"),
        CombatKind::LadderToppled => Some("ladder_toppled"),
        CombatKind::RamHit => Some("ram_hit"),
        CombatKind::GateBroken => Some("gate_broken"),
        CombatKind::GateRepaired => Some("gate_repaired"),
        _ => None,
    }
}

/// Fire an outbound webhook for a combat event, if configured.
pub fn notify_combat(event: &CombatEvent) {
    let Some(name) = webhook_name(event.kind) else {
        return;
    };
    let payload = json!({
        "event": name,
        "tick": event.tick,
        "actor": event.actor,
        "other": event.other,
        "x": event.x,
        "z": event.z,
        "note": event.note,
    });
    emit(name, payload);
}

/// Fire `player_joined_a_kingdom`.
pub fn notify_join(player: &str, kingdom: &str) {
    emit(
        "player_joined_a_kingdom",
        json!({
            "event": "player_joined_a_kingdom",
            "player": player,
            "kingdom": kingdom,
        }),
    );
}

fn emit(name: &str, payload: Value) {
    webhook::enqueue_event(name, payload);
}

/// Fire `player_joined` when someone logs in.
pub fn notify_player_joined(player: &str, uuid: &str) {
    chat::record(player, "joined the realm", "system");
    emit(
        "player_joined",
        json!({
            "event": "player_joined",
            "player": player,
            "uuid": uuid,
        }),
    );
}

/// Fire `player_left` when someone disconnects.
pub fn notify_player_left(player: &str, uuid: &str) {
    chat::record(player, "left the realm", "system");
    emit(
        "player_left",
        json!({
            "event": "player_left",
            "player": player,
            "uuid": uuid,
        }),
    );
}

/// Fire `player_chat` and keep the line for `GET /chat`.
pub fn notify_player_chat(player: &str, message: &str) {
    let message = message.trim();
    if message.is_empty() {
        return;
    }
    let clipped: String = message.chars().take(MAX_MESSAGE).collect();
    chat::record(player, &clipped, "player");
    emit(
        "player_chat",
        json!({
            "event": "player_chat",
            "player": player,
            "message": clipped,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn hmac_is_stable_for_known_bytes() {
        let sig = sign_body("secret", b"{\"event\":\"raid_started\"}");
        assert_eq!(sig.len(), 64);
        assert_eq!(sig, sign_body("secret", b"{\"event\":\"raid_started\"}"));
        assert_ne!(sig, sign_body("other", b"{\"event\":\"raid_started\"}"));
    }

    #[test]
    fn webhook_names_cover_director_events() {
        assert_eq!(webhook_name(CombatKind::RaidStart), Some("raid_started"));
        assert_eq!(webhook_name(CombatKind::Breach), Some("gate_breached"));
        assert_eq!(webhook_name(CombatKind::Capture), Some("town_captured"));
        assert_eq!(
            webhook_name(CombatKind::RamDestroyed),
            Some("ram_destroyed")
        );
        assert_eq!(webhook_name(CombatKind::WarClock), Some("war_clock"));
        assert_eq!(webhook_name(CombatKind::Alarm), Some("town_alarm"));
        assert_eq!(webhook_name(CombatKind::Trebuchet), Some("trebuchet_fired"));
        assert_eq!(
            webhook_name(CombatKind::LaddersRaised),
            Some("ladders_raised")
        );
        assert_eq!(
            webhook_name(CombatKind::Portcullis),
            Some("portcullis_dropped")
        );
        assert_eq!(
            webhook_name(CombatKind::CaptureStarted),
            Some("capture_started")
        );
        assert_eq!(
            webhook_name(CombatKind::CaptureProgress),
            Some("capture_progress")
        );
        assert_eq!(
            webhook_name(CombatKind::CapturePaused),
            Some("capture_paused")
        );
        assert_eq!(webhook_name(CombatKind::FlagChanged), Some("flag_changed"));
        assert_eq!(webhook_name(CombatKind::Bounty), Some("bounty"));
        assert_eq!(webhook_name(CombatKind::RaidStop), Some("raid_stopped"));
        assert_eq!(webhook_name(CombatKind::RankUp), Some("rank_up"));
        assert_eq!(
            webhook_name(CombatKind::SupplyAmbush),
            Some("supply_ambush")
        );
        assert_eq!(
            webhook_name(CombatKind::SupplyArrived),
            Some("supply_arrived")
        );
        assert_eq!(
            webhook_name(CombatKind::RepairStarted),
            Some("repair_started")
        );
        assert_eq!(
            webhook_name(CombatKind::RepairProgress),
            Some("repair_progress")
        );
        assert_eq!(
            webhook_name(CombatKind::RepairFinished),
            Some("repair_finished")
        );
        assert_eq!(webhook_name(CombatKind::Explosion), Some("explosion"));
        assert_eq!(
            webhook_name(CombatKind::SapperPlanted),
            Some("sapper_planted")
        );
        assert_eq!(
            webhook_name(CombatKind::SapperDetonated),
            Some("sapper_detonated")
        );
        assert_eq!(
            webhook_name(CombatKind::LadderPlaced),
            Some("ladder_placed")
        );
        assert_eq!(
            webhook_name(CombatKind::LadderToppled),
            Some("ladder_toppled")
        );
        assert_eq!(webhook_name(CombatKind::RamHit), Some("ram_hit"));
        assert_eq!(webhook_name(CombatKind::GateBroken), Some("gate_broken"));
        assert_eq!(
            webhook_name(CombatKind::GateRepaired),
            Some("gate_repaired")
        );
        assert!(webhook_name(CombatKind::Kill).is_none());
    }

    #[test]
    fn token_compare_is_length_checked_and_equal() {
        let token = "a".repeat(MIN_TOKEN_LEN);
        assert!(token_matches(&token, &token));
        assert!(!token_matches("short", &token));
        assert!(!token_matches(&"b".repeat(MIN_TOKEN_LEN), &token));
        assert!(!token_matches("", &token));
        assert!(!token_is_strong("dev-token"));
        assert!(token_is_strong(&token));
    }

    #[test]
    fn rate_limit_trips_after_cap() {
        let lim = RateLimit::new(3);
        assert!(lim.allow());
        assert!(lim.allow());
        assert!(lim.allow());
        assert!(!lim.allow());
    }

    #[test]
    fn body_over_max_is_rejected_by_gate() {
        let token = "a".repeat(MIN_TOKEN_LEN);
        let state = AppState {
            token: token.clone(),
            limiter: Arc::new(RateLimit::new(100)),
        };
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let err = gate(&headers, &state, MAX_BODY + 1).unwrap();
        assert_eq!(err.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(gate(&headers, &state, 16).is_none());
    }

    #[test]
    fn war_json_has_front_line_fields() {
        let v = war_json();
        assert!(v.get("tick").is_some());
        assert!(v.get("scores").is_some());
        assert!(v.get("clock").is_some());
        assert!(v.get("towns").is_some());
        assert!(v.get("heroes").is_some());
        assert!(v.get("webhook").is_some());
        assert!(v["webhook"].get("dropped").is_some());
        assert!(v["webhook"].get("retried").is_some());
    }

    #[test]
    fn war_map_json_is_compact_and_has_no_invented_columns() {
        let v = war_map_json();
        assert!(v.get("tick").is_some());
        assert!(v.get("as_of_ms").is_some());
        assert!(v.get("scores").is_some());
        assert!(v["towns"].is_array());
        assert!(v["raids"].is_array());
        assert_eq!(v["raids"].as_array().map(Vec::len), Some(0));
        assert!(v.get("webhook").is_some());
        for town in v["towns"].as_array().cloned().unwrap_or_default() {
            assert!(town.get("keep").is_some());
            assert!(town.get("flag").is_some());
            assert!(town.get("gates").is_some());
            assert!(town.get("garrison").is_some());
            assert!(town.get("defenders_alive").is_some());
            assert!(town.get("alarm").is_some());
            assert!(town.get("occupy_hold").is_some());
            assert!(town.get("hold_ticks").is_some());
            assert!(town.get("occupy_ticks").is_some());
            assert_eq!(town.get("hold_ticks"), town.get("occupy_ticks"));
            assert!(town.get("occupy_need").is_some());
            assert!(town.get("retake_hold").is_some());
        }
    }

    #[test]
    fn director_state_includes_repair_summary() {
        let v = director_state();
        assert!(v.get("repair").is_some());
        assert!(v["repair"].get("queued").is_some());
        assert!(v["repair"].get("placed").is_some());
        assert!(v["repair"].get("towns").is_some());
    }

    #[test]
    fn hero_json_lists_name_and_kingdom() {
        let hero = director::Hero {
            kingdom: "alder".to_owned(),
            name: "Sir Aldric".to_owned(),
            title: "marshal".to_owned(),
            line: "Hold the gate.".to_owned(),
        };
        let v = hero_json(&hero);
        assert_eq!(v["kingdom"], "alder");
        assert_eq!(v["name"], "Sir Aldric");
        assert_eq!(v["title"], "marshal");
    }

    #[test]
    fn missing_bearer_is_unauthorized() {
        let token = "a".repeat(MIN_TOKEN_LEN);
        let state = AppState {
            token,
            limiter: Arc::new(RateLimit::new(100)),
        };
        let err = gate(&HeaderMap::new(), &state, 0).unwrap();
        assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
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

    async fn response_json(resp: Response) -> (StatusCode, Value) {
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), MAX_BODY)
            .await
            .unwrap_or_default();
        let value = serde_json::from_slice(&bytes).unwrap_or(json!({}));
        (status, value)
    }

    fn bearer_headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        headers
    }

    #[tokio::test]
    async fn sails_http_contract_war_raid_and_hmac() {
        let token = "a".repeat(MIN_TOKEN_LEN);
        let state = AppState {
            token: token.clone(),
            limiter: Arc::new(RateLimit::new(100)),
        };
        let denied = get_war(State(state.clone()), HeaderMap::new()).await;
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

        let (status, war_json) =
            response_json(get_war(State(state.clone()), bearer_headers(&token)).await).await;
        assert_eq!(status, StatusCode::OK);
        assert!(war_json.get("tick").is_some());
        assert!(war_json.get("towns").is_some());
        assert!(war_json.get("clock").is_some());
        assert!(war_json.get("heroes").is_some());
        assert_eq!(war_json["webhook"]["dropped"], 0);
        assert_eq!(war_json["webhook"]["retried"], 0);

        let denied_map = get_war_map(State(state.clone()), HeaderMap::new()).await;
        assert_eq!(denied_map.status(), StatusCode::UNAUTHORIZED);
        let (map_status, map_json) =
            response_json(get_war_map(State(state.clone()), bearer_headers(&token)).await).await;
        assert_eq!(map_status, StatusCode::OK);
        assert!(map_json.get("as_of_ms").is_some());
        assert!(map_json["towns"].is_array());
        assert!(map_json["raids"].is_array());
        assert!(map_json.get("scores").is_some());

        let (status, state_json) =
            response_json(get_state(State(state.clone()), bearer_headers(&token)).await).await;
        assert_eq!(status, StatusCode::OK);
        assert!(state_json.get("squads").is_some());
        assert!(state_json["squads"].is_array());
        assert!(state_json.get("morale").is_some());
        assert!(state_json["morale"].is_array());
        assert!(state_json.get("enlisted").is_some());
        assert!(state_json["enlisted"].is_array());
        assert!(state_json.get("bounties").is_some());
        assert!(state_json["bounties"].is_array());
        assert!(state_json.get("events").is_some());
        assert!(state_json["events"].is_array());
        assert!(state_json.get("supply").is_some());
        assert!(state_json["supply"].is_array());

        let raid = post_raid(
            State(state),
            bearer_headers(&token),
            Bytes::from_static(br#"{"town":"0,0","size":24,"defenders":8}"#),
        )
        .await;
        assert!(
            raid.status() == StatusCode::SERVICE_UNAVAILABLE
                || raid.status() == StatusCode::BAD_REQUEST,
            "POST /raids should fail closed without a live town, got {}",
            raid.status()
        );

        let body = br#"{"event":"raid_started","town":"0,0"}"#;
        let header = signature_header(&token, body);
        assert!(header.starts_with("sha256="));
        assert!(verify_signature(&token, body, &header));
        assert!(!verify_signature(&token, body, "sha256=00"));
    }

    #[test]
    fn input_validation_rejects_bad_kingdom_town_size_and_chat() {
        assert!(valid_town("0,0"));
        assert!(valid_town("20261025:0:0"));
        assert!(valid_town("here"));
        assert!(!valid_town(""));
        assert!(!valid_town(&"x".repeat(MAX_TOWN + 1)));
        assert!(!valid_town("0,0; drop"));
        assert_eq!(parse_kingdom_side("Alder"), Some(RaidSide::Alder));
        assert_eq!(parse_kingdom_side("raven"), Some(RaidSide::Raven));
        assert!(parse_kingdom_side("pillager").is_none());
        assert!(parse_kingdom_side("").is_none());
        assert!(valid_army_size(1) && valid_army_size(400));
        assert!(!valid_army_size(0) && !valid_army_size(401));
        assert!(valid_text("Herald", MAX_NAME));
        assert!(!valid_text("", MAX_NAME));
        assert!(!valid_text("bad\nname", MAX_NAME));
        assert!(!valid_text(&"h".repeat(MAX_MESSAGE + 1), MAX_MESSAGE));
    }

    #[test]
    fn pick_attack_skips_owned_and_busy_towns() {
        let towns = vec![
            json!({"id": "a", "owner": "alder", "raid_active": false}),
            json!({"id": "b", "owner": "raven", "raid_active": true}),
            json!({"id": "c", "owner": "raven", "raid_active": false}),
            json!({"id": "d", "owner": "pillager", "raid_active": false}),
        ];
        assert_eq!(pick_attack_target("alder", &towns).as_deref(), Some("c"));
        assert_eq!(pick_attack_target("raven", &towns).as_deref(), Some("a"));
        assert!(pick_attack_target("alder", &[]).is_none());
    }

    #[tokio::test]
    async fn auth_rejection_and_action_validation() {
        let token = "b".repeat(MIN_TOKEN_LEN);
        let state = AppState {
            token: token.clone(),
            limiter: Arc::new(RateLimit::new(200)),
        };

        for resp in [
            get_kingdoms(State(state.clone()), HeaderMap::new()).await,
            get_towns(State(state.clone()), HeaderMap::new()).await,
            get_sieges(State(state.clone()), HeaderMap::new()).await,
            get_army(State(state.clone()), HeaderMap::new()).await,
            get_players(State(state.clone()), HeaderMap::new()).await,
            get_chat(State(state.clone()), HeaderMap::new()).await,
        ] {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }

        let (status, kingdoms) =
            response_json(get_kingdoms(State(state.clone()), bearer_headers(&token)).await).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            kingdoms["kingdoms"]
                .as_array()
                .is_some_and(|k| k.len() == 3)
        );

        let (status, army) =
            response_json(get_army(State(state.clone()), bearer_headers(&token)).await).await;
        assert_eq!(status, StatusCode::OK);
        assert!(army.get("size").is_some());
        assert!(army.get("defenders").is_some());

        let spec = get_openapi(State(state.clone()), bearer_headers(&token)).await;
        assert_eq!(spec.status(), StatusCode::OK);

        let bad_chat = post_chat(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from_static(br#"{"name":"","message":"hi"}"#),
        )
        .await;
        assert_eq!(bad_chat.status(), StatusCode::BAD_REQUEST);

        let bad_attack = post_attack(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from_static(br#"{"kingdom":"pillager","town":"0,0"}"#),
        )
        .await;
        assert_eq!(bad_attack.status(), StatusCode::BAD_REQUEST);

        let bad_size = post_army(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from_static(br#"{"size":0}"#),
        )
        .await;
        assert_eq!(bad_size.status(), StatusCode::BAD_REQUEST);

        let bad_kind = post_adventure(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from_static(br#"{"kind":"dragon","town":"0,0"}"#),
        )
        .await;
        assert_eq!(bad_kind.status(), StatusCode::BAD_REQUEST);

        let (status, army_set) = response_json(
            post_army(
                State(state.clone()),
                bearer_headers(&token),
                Bytes::from_static(br#"{"size":40,"defenders":8}"#),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(army_set["army"]["size"], 40);
        assert_eq!(army_set["army"]["defenders"], 8);
        army::clear_army();

        let (status, chat_ok) = response_json(
            post_chat(
                State(state.clone()),
                bearer_headers(&token),
                Bytes::from_static(br#"{"name":"Herald","message":"To arms"}"#),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(chat_ok["ok"], true);

        let attack = post_attack(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from_static(br#"{"kingdom":"alder","town":"0,0","size":24}"#),
        )
        .await;
        assert!(
            attack.status() == StatusCode::SERVICE_UNAVAILABLE
                || attack.status() == StatusCode::BAD_REQUEST
                || attack.status() == StatusCode::CONFLICT,
            "POST /attacks should fail closed without a live world, got {}",
            attack.status()
        );

        let adventure = post_adventure(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from_static(br#"{"kind":"bandit_raid","town":"1,0","size":8}"#),
        )
        .await;
        assert!(
            adventure.status() == StatusCode::SERVICE_UNAVAILABLE
                || adventure.status() == StatusCode::BAD_REQUEST
                || adventure.status() == StatusCode::CONFLICT,
            "POST /adventures should fail closed without a live world, got {}",
            adventure.status()
        );

        let capital_adv = post_adventure(
            State(state),
            bearer_headers(&token),
            Bytes::from_static(br#"{"kind":"bandit_raid","town":"0,0","size":8}"#),
        )
        .await;
        assert_eq!(
            capital_adv.status(),
            StatusCode::CONFLICT,
            "adventures must not target the capital"
        );
        assert!(town_is_capital("0,0"));
        assert!(town_is_capital("20261025:0:0"));
        assert!(!town_is_capital("1,0"));
        assert!(!town_is_capital("20261025:1:0"));
    }

    #[tokio::test]
    async fn mock_director_loop_event_in_decision_action_out() {
        let token = "c".repeat(MIN_TOKEN_LEN);
        let state = AppState {
            token: token.clone(),
            limiter: Arc::new(RateLimit::new(200)),
        };
        let event = json!({
            "event": "town_captured",
            "tick": 2400,
            "note": "20261025:0:1 captured by raven",
        });
        let towns = vec![
            json!({"id": "20261025:0:0", "owner": "alder", "raid_active": false}),
            json!({"id": "20261025:0:1", "owner": "raven", "raid_active": false}),
        ];
        let target = pick_attack_target("alder", &towns).expect("enemy town");
        assert_eq!(target, "20261025:0:1");

        let (status, _) = response_json(
            post_chat(
                State(state.clone()),
                bearer_headers(&token),
                Bytes::from_static(
                    br#"{"name":"Sir Aldric","message":"Raven took the border. We march."}"#,
                ),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let attack = post_attack(
            State(state.clone()),
            bearer_headers(&token),
            Bytes::from(format!(
                r#"{{"kingdom":"alder","town":"{target}","size":24}}"#
            )),
        )
        .await;
        assert!(
            attack.status() == StatusCode::SERVICE_UNAVAILABLE
                || attack.status() == StatusCode::BAD_REQUEST
                || attack.status() == StatusCode::CONFLICT
        );

        let body = serde_json::to_vec(&event).unwrap();
        let header = signature_header(&token, &body);
        assert!(verify_signature(&token, &body, &header));
        assert_eq!(event["event"], "town_captured");
    }
}
