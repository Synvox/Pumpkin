# Kingdoms director app

```text
  Minecraft clients
          |
          v
  Pumpkin + pumpkin-kingdoms          Cloudflare Tunnel
  127.0.0.1:25565  (game)             https://pumpkin.example.com
  127.0.0.1:8742   (director HTTP) ---------> KINGDOMS_SERVER_URL
          |  POST signed webhooks
          v
  director-app  (this crate, or a Sails site)
  127.0.0.1:8743 /webhooks/kingdoms
          |
          +--> HMAC + ts/id replay guard
          +--> WarModel (webhooks + GET /war /kingdoms)
          +--> decideWar (deterministic alder/raven targets)
          +--> POST /attacks  POST /chat   (429 backoff, < 20 req/s)
          +--> LLM hook (off unless KINGDOMS_LLM_URL)
```

The Minecraft server never waits on the director. Webhooks are HMAC-SHA256 of the raw body (`X-Kingdoms-Signature`). The app rejects bad signatures and envelopes outside a 300 s window. Repeated `id`s are not applied twice; the HTTP handler ACKs them with 200 so the server's worker does not retry. Observational GETs do not pause the war clock; mutating POSTs do, which is why the loop stays well under 20 requests/s and serialises posts. `POST /attacks` returns 503 with `Retry-After: 2` while a town plan is still warming; the director does not cooldown on that, and the server generates that cell on a blocking thread so hinterland warmup does not starve the first siege.

Strategy is a pure function of the `/war` snapshot: each of alder and raven picks the quiet enemy town with the lowest garrison (rival kingdom first, then pillager), sizes the army from that garrison, and writes the reasons into the decision trace. There is no hardcoded warmup probe of `0,0`. If `/war` is still empty the loop waits. After a 409 the director refreshes `/war` and stops retrying a town that is already held or resolved. Chat replies are rate-limited per player and globally. The LLM hook is a no-op unless `KINGDOMS_LLM_URL` is set; tests inject a mock. The webhook handler only ACKs; the poll timer runs the decision loop so HMAC replies stay inside the server's 2 s timeout.
