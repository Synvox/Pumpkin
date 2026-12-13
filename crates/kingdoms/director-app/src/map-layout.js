/**
 * Parchment layout and capture-progress math. Shared by the HTML map and tests.
 * occupy_hold is ticks on the flag plate; occupy_need is raiders required;
 * hold_ticks is the flip length (default 200). Never divide hold by need.
 */

export const DEFAULT_HOLD_TICKS = 200;
export const PLOT_W = 1000;
export const PLOT_H = 700;
export const PLOT_MARGIN = 12;
export const KEEP_R = 12;
export const FLAG_R = 16;
export const CAMP_R = 14;
export const COLUMN_R = 12;
export const ALARM_R = 42;

export function holdTicksOf(row, war) {
  for (const c of [
    row?.hold_ticks,
    row?.occupy_ticks,
    row?.holdTicks,
    war?.hold_ticks,
    war?.occupy_ticks,
    war?.holdTicks,
  ]) {
    const n = Number(c);
    if (Number.isFinite(n) && n > 0) {
      return n;
    }
  }
  return DEFAULT_HOLD_TICKS;
}

/** Bar fill in 0..1 of hold_ticks. occupy_need must not be the denominator. */
export function captureBarWidth(hold, ticks) {
  const h = Number(hold);
  const t = Number(ticks);
  if (!Number.isFinite(h) || h <= 0 || !Number.isFinite(t) || t <= 0) {
    return 0;
  }
  return Math.min(1, Math.max(0, h / t));
}

export function captureCaption({
  occupyHold = 0,
  occupyNeed = 0,
  holdTicks = DEFAULT_HOLD_TICKS,
  flagStatus = "idle",
  retakeHold = 0,
} = {}) {
  const capturing = Number(occupyHold) > 0;
  const reclaiming =
    String(flagStatus) === "reclaiming" ||
    (!capturing && Number(retakeHold) > 0);
  const hold = capturing ? Number(occupyHold) : Number(retakeHold) || 0;
  if (hold <= 0) {
    return null;
  }
  const pct = Math.round(captureBarWidth(hold, holdTicks) * 100);
  const need = Number(occupyNeed) > 0 ? Number(occupyNeed) : 3;
  const verb = reclaiming ? "reclaiming" : "capturing";
  return `${verb} ${pct}% · needs ${need} on the plate`;
}

export function captureFields(row, war) {
  const occupyHold = Number(row?.occupy_hold ?? row?.occupyHold ?? 0) || 0;
  const occupyNeed = Number(row?.occupy_need ?? row?.occupyNeed ?? 0) || 0;
  const retakeHold = Number(row?.retake_hold ?? row?.retakeHold ?? 0) || 0;
  const holdTicks = holdTicksOf(row, war);
  const flagStatus = String(row?.flag_status || row?.flagStatus || "idle");
  const hold = occupyHold > 0 ? occupyHold : retakeHold;
  return {
    occupyHold,
    occupyNeed,
    retakeHold,
    holdTicks,
    flagStatus,
    capturePct: captureBarWidth(hold, holdTicks),
    barWidth: captureBarWidth(hold, holdTicks),
    captureCaption: captureCaption({
      occupyHold,
      occupyNeed,
      holdTicks,
      flagStatus,
      retakeHold,
    }),
  };
}

export function boundsOf(view) {
  const pts = [];
  const towns = view.towns || [];
  for (const t of towns) {
    if (t.keep) pts.push(t.keep);
    if (t.flag && (t.flag.x !== t.keep?.x || t.flag.z !== t.keep?.z)) {
      pts.push(t.flag);
    }
  }
  for (const r of view.raids || []) {
    if (r.camp) pts.push(r.camp);
    if (r.column) pts.push(r.column);
  }
  if (pts.length === 0) {
    return { minX: -240, maxX: 240, minZ: -168, maxZ: 168 };
  }
  let minX = Infinity;
  let maxX = -Infinity;
  let minZ = Infinity;
  let maxZ = -Infinity;
  for (const p of pts) {
    minX = Math.min(minX, p.x);
    maxX = Math.max(maxX, p.x);
    minZ = Math.min(minZ, p.z);
    maxZ = Math.max(maxZ, p.z);
  }
  const cx = (minX + maxX) / 2;
  const cz = (minZ + maxZ) / 2;
  const uniqueKeeps = new Set(
    towns.filter((t) => t.keep).map((t) => `${t.keep.x},${t.keep.z}`),
  );
  const raidPts = (view.raids || []).filter((r) => r.camp || r.column).length;
  if (uniqueKeeps.size <= 1 && raidPts === 0) {
    const MIN = 480;
    if (maxX - minX < MIN) {
      minX = cx - MIN / 2;
      maxX = cx + MIN / 2;
    }
    if (maxZ - minZ < MIN) {
      minZ = cz - MIN / 2;
      maxZ = cz + MIN / 2;
    }
  }
  const aspect = PLOT_W / PLOT_H;
  let dx = Math.max(1, maxX - minX);
  let dz = Math.max(1, maxZ - minZ);
  if (dx / dz > aspect) {
    const want = dx / aspect;
    minZ = cz - want / 2;
    maxZ = cz + want / 2;
    dz = want;
  } else {
    const want = dz * aspect;
    minX = cx - want / 2;
    maxX = cx + want / 2;
    dx = want;
  }
  const pad = Math.max(20, Math.max(dx, dz) * 0.04);
  return {
    minX: minX - pad,
    maxX: maxX + pad,
    minZ: minZ - pad,
    maxZ: maxZ + pad,
  };
}

export function project(b, x, z, w = PLOT_W, h = PLOT_H) {
  const dx = b.maxX - b.minX || 1;
  const dz = b.maxZ - b.minZ || 1;
  return {
    x: ((x - b.minX) / dx) * w,
    y: ((z - b.minZ) / dz) * h,
  };
}

export function labelBox(lab) {
  const size = lab.size || 12;
  const w = Math.max(40, String(lab.text || "").length * size * 0.58);
  const h = size + 8;
  const x = lab.anchor === "end" ? lab.x - w : lab.x;
  return { x, y: lab.y - size + 2, w, h };
}

export function boxesOverlap(a, b, pad = 4) {
  return (
    a.x < b.x + b.w + pad &&
    a.x + a.w + pad > b.x &&
    a.y < b.y + b.h + pad &&
    a.y + a.h + pad > b.y
  );
}

export function markerBoxes(view, b, w = PLOT_W, h = PLOT_H) {
  const boxes = [];
  const add = (cx, cy, r) => {
    boxes.push({ x: cx - r, y: cy - r, w: r * 2, h: r * 2 });
  };
  for (const t of view.towns || []) {
    if (!t.keep) continue;
    const keep = project(b, t.keep.x, t.keep.z, w, h);
    add(keep.x, keep.y, KEEP_R);
    if (t.flag) {
      const f = project(b, t.flag.x, t.flag.z, w, h);
      add(f.x + 4, f.y - 6, FLAG_R);
    }
  }
  for (const r of view.raids || []) {
    if (r.camp) {
      const p = project(b, r.camp.x, r.camp.z, w, h);
      add(p.x, p.y, CAMP_R);
    }
    if (r.column) {
      const p = project(b, r.column.x, r.column.z, w, h);
      add(p.x, p.y, COLUMN_R);
    }
  }
  return boxes;
}

function clampLabel(lab, plot) {
  const box = labelBox(lab);
  let { x, y, anchor } = lab;
  if (box.x < PLOT_MARGIN) {
    if (anchor === "end") {
      anchor = "start";
      x = PLOT_MARGIN;
    } else {
      x += PLOT_MARGIN - box.x;
    }
  }
  const box2 = labelBox({ ...lab, x, y, anchor });
  if (box2.x + box2.w > plot.w - PLOT_MARGIN) {
    anchor = "end";
    x = plot.w - PLOT_MARGIN;
  }
  const box3 = labelBox({ ...lab, x, y, anchor });
  if (box3.y < PLOT_MARGIN) {
    y += PLOT_MARGIN - box3.y;
  }
  const box4 = labelBox({ ...lab, x, y, anchor });
  if (box4.y + box4.h > plot.h - PLOT_MARGIN) {
    y -= box4.y + box4.h - (plot.h - PLOT_MARGIN);
  }
  return { ...lab, x, y, anchor };
}

export function placeLabels(labels, markers = [], plot = { w: PLOT_W, h: PLOT_H }) {
  const placed = [];
  const LINE = 16;
  for (const raw of labels) {
    let lab = { ...raw };
    const captionRight = raw.prefer === "keep";
    if (captionRight && lab.anchor !== "end") {
      lab.x = (raw.markerX ?? lab.x) + KEEP_R + FLAG_R;
      lab.anchor = "start";
    }
    let guard = 0;
    while (guard++ < 36) {
      lab = clampLabel(lab, plot);
      const box = labelBox(lab);
      const hitPlaced = placed.some((p) => boxesOverlap(box, labelBox(p)));
      const hitMark = markers.some((m) => boxesOverlap(box, m, 6));
      const inPlot =
        box.x >= PLOT_MARGIN - 0.5 &&
        box.y >= PLOT_MARGIN - 0.5 &&
        box.x + box.w <= plot.w - PLOT_MARGIN + 0.5 &&
        box.y + box.h <= plot.h - PLOT_MARGIN + 0.5;
      if (!hitPlaced && !hitMark && inPlot) {
        break;
      }
      lab.y += LINE;
      if (guard === 10) {
        lab.x += lab.anchor === "end" ? -20 : 20;
        lab.y = raw.y;
      }
      if (guard === 20) {
        lab.anchor = lab.anchor === "end" ? "start" : "end";
        lab.x = raw.x;
        lab.y = raw.y + LINE;
      }
    }
    placed.push(clampLabel(lab, plot));
  }
  return placed;
}

export function layoutMap(view, w = PLOT_W, h = PLOT_H) {
  const b = boundsOf(view);
  const plot = { w, h };
  const markers = markerBoxes(view, b, w, h);
  const labels = [];
  for (const t of view.towns || []) {
    if (!t.keep) continue;
    const keep = project(b, t.keep.x, t.keep.z, w, h);
    const east = keep.x > w * 0.82;
    labels.push({
      x: east ? keep.x - (KEEP_R + FLAG_R) : keep.x + KEEP_R + FLAG_R,
      y: keep.y - 8,
      size: 12,
      anchor: east ? "end" : "start",
      prefer: "keep",
      markerX: keep.x,
      text: t.caption || "",
    });
  }
  for (const r of view.raids || []) {
    if (r.camp) {
      const p = project(b, r.camp.x, r.camp.z, w, h);
      labels.push({
        x: p.x + CAMP_R + 4,
        y: p.y + CAMP_R + 12,
        size: 11,
        anchor: "start",
        text: r.caption || "",
      });
      if (!r.column) {
        labels.push({
          x: p.x + CAMP_R + 4,
          y: p.y + CAMP_R + 26,
          size: 11,
          anchor: "start",
          text: "column unknown (abstract front)",
        });
      }
    }
    if (r.column) {
      const p = project(b, r.column.x, r.column.z, w, h);
      labels.push({
        x: p.x + COLUMN_R + 4,
        y: p.y - COLUMN_R - 4,
        size: 11,
        anchor: "start",
        text: r.columnCaption || "",
      });
    }
  }
  const placed = placeLabels(
    labels.filter((l) => l.text),
    markers,
    plot,
  );
  return { bounds: b, plot, markers, labels: placed };
}
