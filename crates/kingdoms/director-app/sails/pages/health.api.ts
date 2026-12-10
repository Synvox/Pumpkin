---
methods: [GET]
security: definer
---
respond(200, JSON.stringify({ ok: true, service: "kingdoms-director" }), "application/json");
