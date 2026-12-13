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
        if (event.note.includes(t.id)) {
          return { ...t, raid_active: true, raiders: event.other ?? t.raiders };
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
