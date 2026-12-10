import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

function ensureParent(path) {
  if (!path) {
    return;
  }
  try {
    mkdirSync(dirname(path), { recursive: true });
  } catch {
    // parent may already exist
  }
}

export class DecisionTrace {
  constructor(path) {
    this.path = path || "";
    this.lines = [];
    if (this.path) {
      ensureParent(this.path);
      writeFileSync(this.path, "");
    }
  }

  line(entry) {
    const rec =
      typeof entry === "string"
        ? { at: new Date().toISOString(), message: entry }
        : { at: new Date().toISOString(), ...entry };
    const text = JSON.stringify(rec);
    this.lines.push(text);
    if (this.path) {
      appendFileSync(this.path, `${text}\n`);
    }
    return rec;
  }

  dump() {
    return this.lines.join("\n");
  }
}
