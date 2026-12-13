# Kingdoms director contract (Sails)

Machine-readable copy: [`openapi.yaml`](openapi.yaml). This is the server side of the AI game director loop: poll state, receive signed webhooks, send actions. Off unless a bearer token is set.

## Enable

| Env | |
| --- | --- |
| `KINGDOMS_HTTP_TOKEN` | Bearer token, **≥ 32 characters**. Alias `KINGDOMS_DIRECTOR_TOKEN`. Setting this turns the listener on. |
| `KINGDOMS_HTTP=1` | Also turns it on (still needs the token). Alias `KINGDOMS_DIRECTOR_HTTP`. |
| `KINGDOMS_HTTP_BIND` | Default `127.0.0.1:8742` (localhost so a Cloudflare Tunnel can expose it). |
| `KINGDOMS_HTTP_WEBHOOK` | Optional URL. The server POSTs signed JSON events here. |
| `KINGDOMS_HTTP_WEBHOOK_SECRET` | HMAC key (defaults to the bearer token). |

No token, or a token shorter than 32 characters, refuses to bind. Bodies over 16 KiB return 413. More than 20 requests per second return 429. Auth is `Authorization: Bearer <token>`, compared in constant time.

Observational GETs (`/war`, `/war/map`, `/kingdoms`, `/towns`, `/sieges`, `/army`, `/players`, `/chat`, `/lines`, `/heroes`, `/openapi.yaml`) do **not** pause the in-game war clock. Mutating calls that succeed with a bearer token pause it for 30 s.

## State

| Method | Path | |
| --- | --- | --- |
| GET | `/war` | Front-line map: tick, scores, clock, towns, heroes, webhook counters (`enqueued`/`dropped`/`sent`/`failed`/`retried`). Observational. Towns include the spawn capital and any cached plans even while hinterland warmup is still running. `garrison` / `defenders` is the standing combat garrison (or virtual defenders while mustering), never a live 0 before soldiers spawn. `defenders_alive` is the wired count during a materialized raid. `army` is the ordered host size; `raiders` is living bodies once the raid is live, otherwise `army`. Capture progress is `occupy_hold` ticks toward `hold_ticks` (alias `occupy_ticks`, from `hold_ticks()`, default 200). `occupy_need` is raiders required on the plate, not the hold length. `retake_hold` is defender reclaim ticks. Each town also has `gates`, `camp` / `column` (null unless a raid is live with real soldier positions), and `defenders_killed` / `raiders_killed`. |
| GET | `/war/map` | Compact observational snapshot for a war map: towns (keep, gates, flag, garrison, defenders_alive, alarm, occupy_hold / hold_ticks / occupy_need) and active raids (camp, column, target, army/live counts, mustering, kills, gate breached). `column` is the mean XZ of living/ghost raiders; it is omitted (null) for abstract fronts so the map never interpolates a march. |
| GET | `/state` | Battles, players, squads, morale, events, army, webhook counters. Pauses the clock. |
| GET | `/kingdoms` | `{ kingdoms: [{ id, score, towns, garrison }] }` for alder, raven, pillager. |
| GET | `/towns` | Towns with `owner`, `occupy_hold` / `hold_ticks` / `occupy_need` (plate ticks, hold length, raiders needed), `defenders` (garrison). |
| GET | `/towns/{id}` | One battle object. 404 if unknown. |
| GET | `/sieges` | Towns with `raid_active: true`. |
| GET | `/army` | `{ size, defenders, live_budget, spawn_batch, overridden }`. |
| GET | `/players` | Logged-in players (name, uuid, kingdom, position). |
| GET | `/chat` | Last 64 lines: `{ at, name, message, kind }` (`player`, `herald`, `captain`, `system`). |
| GET | `/openapi.yaml` | This contract. |

## Actions

Every field is validated. Unknown kingdom, empty chat, size outside `1..=400`, adventure size outside `1..=24`, or a town id with junk characters returns 400.

| Method | Path | Body | |
| --- | --- | --- | --- |
| POST | `/attacks` | `{ kingdom: "alder"\|"raven", town, size?, defenders? }` | Launch a siege through the existing raid/siege code. Generates that town's plan on a blocking thread if it is not ready yet, so a director is not stuck behind hinterland warmup. 409 if that kingdom already owns the town or a raid is running. 503 if no overworld, or the plan still cannot be built (`Retry-After: 2`). |
| POST | `/army` | `{ size, defenders? }` | Same as `/kingdom army`. Missing `defenders` fields N vs N. |
| POST | `/chat` | `{ name, message }` | Broadcast `[name] message` as a herald/NPC. `name` 1..=32, `message` 1..=256, no control chars. |
| POST | `/adventures` | `{ kind: "bandit_raid"\|"road_raid", town, size? }` | Small pillager raid (default 8, max 24) on a non-capital town road. 409 if the capital is already under siege, or if the town is the capital, so the default war can still resolve. |
| POST | `/raids` | `{ town, size?, defenders?, side? }` | Legacy start-raid. Prefer `/attacks`. |
| POST | `/raids/{id}/stop` | | Stop that raid. |
| POST | `/heroes` | `{ kingdom, name, title?, line? }` | Name a marshal (does not pause the clock). |
| POST | `/heroes/{kingdom}/shout` | `{ text }` | Shout as that hero. |
| POST | `/lines` | `{ event, text }` | Override a captain shout line. |

## Webhooks

`POST` JSON to `KINGDOMS_HTTP_WEBHOOK`. Header `X-Kingdoms-Signature: sha256=<hex>` is HMAC-SHA256 of the **raw body** with `KINGDOMS_HTTP_WEBHOOK_SECRET` (or the bearer token). Verify the bytes you received; do not re-encode.

Every envelope includes `id` (UUID) and `ts` (unix seconds) so a director can reject replays (timestamp window + id dedupe). The in-repo Sails director app lives in [`director-app/`](director-app/).

The server never waits on the webhook from the tick: events go on a bounded queue of 256 (`try_send` of the JSON value). The worker encodes, HMAC-signs, and POSTs, then retries 4 times with backoff (50 ms, 100 ms, 200 ms, 400 ms). A full queue drops the newest event and increments `webhook.dropped` on `GET /war` and `GET /state`. `retried` counts worker re-attempts after 5xx/429. 4xx other than 429 is not retried. Timeout is 2 s per attempt. Each POST uses `Connection: close` so a slow or closed director socket is not reused; a 200 ACK of a duplicate `id` is how the director tells the worker the envelope was already applied. Signing on the tick used to `tokio::spawn` a client from Simulation-0 and panic when no reactor was running.

Required events for a director loop:

| `event` | when |
| --- | --- |
| `raid_started` | Siege armed (`actor` is raid id, `other` is size). |
| `raid_stopped` | Siege ended. |
| `town_captured` | Occupy or retake hold completed. |
| `player_joined` | A player logged in. `{ player, uuid }` |
| `player_left` | A player disconnected. `{ player, uuid }` |
| `player_chat` | A player sent chat. `{ player, message }` |
| `player_joined_a_kingdom` | `/kingdom join`. `{ player, kingdom }` |

Shared envelope for combat events:

```json
{ "event": "raid_started", "id": "8f2c1a6e-4b0d-4c3a-9e11-2b7d4f90a1c2", "ts": 1733850000, "tick": 1600, "actor": 1, "other": 40, "x": 1551.0, "z": 485.0, "note": "20261025:0:0 raid 1 size 40" }
```

## Director loop

```text
event in (webhook town_captured / player_chat)
  → GET /war and /kingdoms
  → pick a quiet enemy town
  → POST /attacks  (or POST /adventures for a road bandit raid)
  → POST /chat as a named herald
```

The Sails director app (HMAC, replay window, deterministic attacks, chat, 429 backoff) lives in [`director-app/`](director-app/). It is the hosted loop; `kingdoms-mock-director` stays as a tiny in-repo client.

```bash
node crates/kingdoms/director-app/src/server.js
node --test crates/kingdoms/director-app/test
```

In-repo mock client:

```bash
cargo run -p pumpkin-kingdoms --bin kingdoms-mock-director -- --self-test --log /tmp/round26-e2e.log
```

Against a live server:

```bash
KINGDOMS_HTTP_TOKEN=$TOKEN KINGDOMS_HTTP_WEBHOOK=http://127.0.0.1:8743/ \
  cargo run -p pumpkin --release   # from a scratch world dir

cargo run -p pumpkin-kingdoms --bin kingdoms-mock-director -- \
  --base http://127.0.0.1:8742 --token "$TOKEN" --town 0,0 --listen 127.0.0.1:8743
```

Live soak (poll `/war`, POST `/attacks` `/chat` `/adventures` once a minute, receive signed webhooks). Default size starts one pillager `/raids` (the soak that occupies). `--army 200` sets the overlay through `/kingdom army` (master's path) and starts the war-clock first front (`/attacks` raven-on-alder on this branch). If `/attacks` is missing, the soak falls back to `POST /raids` at that army size so master 200v200 still fights. Kingdom army waves are tagged `kingdoms:raider` so an open plate dests the mast, not the outer town gate. Raid ghosts rematerialise at the cull ring derived from the server's `view_distance`, `simulation_distance`, and raid-entity tracking range, one chunk outside the client-visible entity cylinder. They become walking entities only when their dest is also inside that ring (the mast after the plate opens). Rematerialised raiders are `persistence_required` so vanilla's 128-block monster despawn does not delete the body. The soak uses the shipped Java defaults (`view_distance` 16, `simulation_distance` 10), same as round 25; the bot reports `view_distance` 16. A dest still on the outer gate stays a sliding ghost. `/attacks` still posts every minute and 409s while that raid is running, and 409s again after the capital falls, so a minute-loop cannot stack packed fronts on the resolved war. The soak bot stands on the keep deck (`y=175`); the bailey at `y=80` is in-wall, and a bot on the outer gate road live-ticks the curtain blender.

```bash
kingdoms-mock-director --soak-seconds 720 --base http://127.0.0.1:8742 \
  --token "$TOKEN" --listen 127.0.0.1:8743 --log /tmp/soak.log
```
