# Kingdoms AI director (Sails)

Standalone director for the kingdoms HTTP API. It verifies signed webhooks, keeps a war model, picks attack targets with a deterministic strategy, answers player chat, and backs off on 429s. Nothing here is enabled on the Minecraft server by default.

## Env

| Variable | |
| --- | --- |
| `KINGDOMS_SERVER_URL` | Pumpkin director API, default `http://127.0.0.1:8742`. Through a tunnel this is `https://<tunnel-host>`. |
| `KINGDOMS_HTTP_TOKEN` | Bearer token, **≥ 32 characters**. Same value as the server. Alias `KINGDOMS_DIRECTOR_TOKEN`. |
| `KINGDOMS_HTTP_WEBHOOK_SECRET` | HMAC key. Defaults to the bearer token. |
| `KINGDOMS_DIRECTOR_BIND` | Webhook listen address, default `127.0.0.1:8743`. |
| `KINGDOMS_DIRECTOR_POLL_MS` | State poll period, default `5000`. |
| `KINGDOMS_DIRECTOR_DECISION_MS` | Unused reserved interval (the poll runs the decision loop). |
| `KINGDOMS_REPLAY_WINDOW_SECS` | Reject webhook `ts` outside this window, default `300`. |
| `KINGDOMS_CHAT_RATE_MS` | Per-player chat reply cooldown, default `15000`. |
| `KINGDOMS_LLM_URL` | Optional OpenAI-compatible chat completions URL. Empty = off. |
| `KINGDOMS_LLM_MODEL` | Model name when the LLM hook is on. |
| `KINGDOMS_LLM_TOKEN` | Bearer for the LLM URL. Never commit this. |
| `KINGDOMS_DECISION_LOG` | Append-only JSON lines of why each target was picked. |
| `KINGDOMS_TRAFFIC_LOG` | JSON snapshot of webhook/API counts, 429s, retries. |

The parchment war map is public and read-only: `GET /map` (HTML) and `GET /map.json` (view-model). It never sees the bearer token or webhook secret. On Sails the same page is the site root and `/map.json`.

No API keys are stored in this tree. Set `KINGDOMS_LLM_TOKEN` only in the process environment or a Sails secret.

## Local run

On the Minecraft host:

```bash
export TOKEN="$(openssl rand -hex 24)"
export KINGDOMS_HTTP=1
export KINGDOMS_HTTP_TOKEN=$TOKEN
export KINGDOMS_HTTP_BIND=127.0.0.1:8742
export KINGDOMS_HTTP_WEBHOOK=http://127.0.0.1:8743/webhook
export KINGDOMS_HTTP_WEBHOOK_SECRET=$TOKEN
export KINGDOMS_WAR_CLOCK=0

# scratch world dir, because Pumpkin writes config and worlds into cwd
cargo run --manifest-path /path/to/Pumpkin/Cargo.toml -p pumpkin
```

Director (same host, or any host that can reach the API):

```bash
export KINGDOMS_SERVER_URL=http://127.0.0.1:8742
export KINGDOMS_HTTP_TOKEN=$TOKEN
export KINGDOMS_HTTP_WEBHOOK_SECRET=$TOKEN
export KINGDOMS_DIRECTOR_BIND=127.0.0.1:8743
node crates/kingdoms/director-app/src/server.js
# then open http://127.0.0.1:8743/map
```

Tests (no Minecraft, no network keys):

```bash
node --test crates/kingdoms/director-app/test/*.test.js
```

Live e2e (boots pumpkin, the director, and `kingdoms-raid-bot`):

```bash
node crates/kingdoms/director-app/scripts/live-e2e.js
```

## Cloudflare Tunnel

The API binds localhost so it is not on a public NIC. Point a tunnel at `127.0.0.1:8742` only.

```yaml
# ~/.cloudflared/config.yml
tunnel: <tunnel-id>
credentials-file: /home/pumpkin/.cloudflared/<tunnel-id>.json
ingress:
  - hostname: pumpkin-api.example.com
    service: http://127.0.0.1:8742
  - service: http_status:404
```

```bash
cloudflared tunnel run
```

On the director, `KINGDOMS_SERVER_URL=https://pumpkin-api.example.com`. Sails `fetch` only allows ports 80/443/8080/8443, so the tunnel must be HTTPS on 443.

Point the server at the director with `KINGDOMS_HTTP_WEBHOOK=https://<director-host>/webhook` (or `/webhooks/kingdoms` on Sails).

## Deploy on Sails

Sails has no npm. This app is zero-dependency ESM so the same `src/` files can run as `*.api.ts` handlers.

1. Copy `crates/kingdoms/director-app/` into a Sails repo (or clone this tree there).
2. Treat `sails/` as the site root: `sails.site.json` plus `pages/`.
3. Store the token and webhook secret with `secret open --origin https://pumpkin-api.example.com` (the tunnel origin). Put the `ssec_…` tokens in the mount `.env`:

   ```
   KINGDOMS_SERVER_URL=https://pumpkin-api.example.com
   KINGDOMS_HTTP_TOKEN=ssec_kingdoms-token
   KINGDOMS_HTTP_WEBHOOK_SECRET=ssec_kingdoms-webhook
   ```

4. `ship create --path sails` (or the directory you copied `sails/` into).
5. Cron the tick: `echo 'curl -sS https://<site>/tick' | cron '*/2 * * * *'`
6. Set `KINGDOMS_HTTP_WEBHOOK=https://<site>/webhooks/kingdoms` on the Minecraft host.
7. Open `https://<site>/` for the live war map (`/map.json` is the public snapshot).

Webhook POSTs are verified on Sails and return quickly. The tick handler polls `/war` and `/kingdoms`, then POSTs `/attacks` and `/chat`. It waits when `/war` has no towns (no `0,0` probe). LLM narrative stays off unless you also store `KINGDOMS_LLM_TOKEN` against the LLM origin. The map page is public; tick and webhook routes keep the secrets.

## Strategy

Deterministic: alder and raven each attack the quiet enemy town with the lowest garrison, preferring the rival kingdom over pillager. Army size is `clamp(max(16, ceil(garrison * 1.25) + 8), 16, 80)`. Reasons are written to `KINGDOMS_DECISION_LOG`. A kingdom that already has a raid is skipped. Posts are serialised and 429s honour `Retry-After`.
