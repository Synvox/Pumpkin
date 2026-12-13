/** In-memory war model: webhooks plus periodic GET /war and /kingdoms polls. */

export class WarModel {
  constructor() {
    this.war = { tick: 0, towns: [], scores: {}, clock: {}, webhook: {} };
    this.kingdoms = [];
    this.chat = [];
    this.players = [];
    this.events = [];
    this.updatedAt = 0;
    this.lastError = null;
  }

  applyWar(war) {
    if (!war || typeof war !== "object") {
      return;
    }
    this.war = {
      ...this.war,
      ...war,
      towns: Array.isArray(war.towns) ? war.towns : this.war.towns,
    };
    this.updatedAt = Date.now();
    this.lastError = null;
  }

  applyKingdoms(payload) {
    const rows = payload?.kingdoms;
    if (Array.isArray(rows)) {
      this.kingdoms = rows;
      this.updatedAt = Date.now();
    }
  }

  applyChat(payload) {
    const rows = payload?.chat;
    if (Array.isArray(rows)) {
      this.chat = rows.slice(-64);
    }
  }

  applyPlayers(payload) {
    const rows = payload?.players;
    if (Array.isArray(rows)) {
      this.players = rows;
    }
  }

  applyEvent(event) {
    if (!event || typeof event !== "object") {
      return;
    }
    this.events.push(event);
    if (this.events.length > 256) {
      this.events.splice(0, this.events.length - 256);
    }
    const name = String(event.event || "");
    if (name === "town_captured" && event.note) {
      const towns = Array.isArray(this.war.towns) ? this.war.towns : [];
      this.war.towns = towns.map((t) => {
        if (event.note.includes(t.id)) {
          return { ...t, raid_active: false };
        }
        return t;
      });
    }
    if (name === "raid_started" && event.note) {
      const towns = Array.isArray(this.war.towns) ? this.war.towns : [];
      this.war.towns = towns.map((t) => {
        if (event.note.includes(t.id) || event.town === t.id) {
          const camp =
            Number.isFinite(Number(event.x)) && Number.isFinite(Number(event.z))
              ? { x: Number(event.x), z: Number(event.z) }
              : t.camp;
          return {
            ...t,
            raid_active: true,
            raiders: event.other ?? t.raiders,
            camp,
          };
        }
        return t;
      });
    }
    if (name === "capture_progress") {
      // HUD note is `flag capture {occupy.max(retake)}/{hold_ticks}`; actor is
      // that meter, other is occupy_need (raiders on the plate). Never treat
      // actor/other as a progress fraction.
      const towns = Array.isArray(this.war.towns) ? this.war.towns : [];
      const parsed = String(event.note || "").match(/flag capture (\d+)\/(\d+)/);
      this.war.towns = towns.map((t) => {
        if (event.note?.includes(t.id) || event.town === t.id) {
          const meter = parsed
            ? Number(parsed[1])
            : Number(event.actor);
          const ticks = parsed
            ? Number(parsed[2])
            : t.hold_ticks || t.occupy_ticks;
          const occupy = Number(t.occupy_hold) || 0;
          const retake = Number(t.retake_hold) || 0;
          const next = {
            ...t,
            hold_ticks: ticks || t.hold_ticks,
            occupy_ticks: ticks || t.occupy_ticks,
          };
          if (occupy === 0 && Number.isFinite(meter) && meter > 0) {
            next.retake_hold = Math.max(retake, meter);
          }
          return next;
        }
        return t;
      });
    }
    if (name === "town_alarm") {
      const towns = Array.isArray(this.war.towns) ? this.war.towns : [];
      this.war.towns = towns.map((t) => {
        if (event.note?.includes(t.id) || event.town === t.id) {
          return { ...t, alarm: true };
        }
        return t;
      });
    }
    this.updatedAt = Date.now();
  }

  snapshot() {
    return {
      tick: this.war.tick,
      towns: this.war.towns,
      scores: this.war.scores,
      kingdoms: this.kingdoms,
      players: this.players,
      chat: this.chat.slice(-16),
      events: this.events.slice(-16),
      updatedAt: this.updatedAt,
      lastError: this.lastError,
    };
  }
}
