//! Coarse height field used by the planner.
//!
//! Samples come from vanilla's noise column sampler so the plan is a function of
//! seed + cell, not of which chunks have already been generated.

use std::sync::{Arc, OnceLock, RwLock, Weak};

use pumpkin_world::generation::generator::WorldGenerator;
use pumpkin_world::generation::structure::structures::HeightSampler;

/// Spacing of planner height samples, in blocks.
pub const SAMPLE_STEP: i32 = 8;

/// Max height range under a house lot. Terraced bays take 1–2 each, so 6 is
/// three steps, not a flattened pad. More than this: reject, rotate or split.
pub const MAX_LOT_RELIEF: i32 = 6;

/// Max cut or fill, in blocks, under any building column.
pub const MAX_CUT_FILL: i32 = 3;

static GENERATORS: OnceLock<RwLock<Vec<(u64, Weak<WorldGenerator>)>>> = OnceLock::new();

fn generators() -> &'static RwLock<Vec<(u64, Weak<WorldGenerator>)>> {
    GENERATORS.get_or_init(|| RwLock::new(Vec::new()))
}

/// Remembers a world generator so the decorator can sample heights later.
pub fn register_world_gen(world_gen: Arc<WorldGenerator>) {
    let seed = world_gen.seed();
    let weak = Arc::downgrade(&world_gen);
    let mut guard = generators()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.retain(|(s, existing)| *s != seed && existing.strong_count() > 0);
    guard.push((seed, weak));
}

/// Upgrades a previously registered generator for `seed`.
#[must_use]
pub fn world_gen_for(seed: u64) -> Option<Arc<WorldGenerator>> {
    let guard = generators()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .iter()
        .find(|(s, _)| *s == seed)
        .and_then(|(_, weak)| weak.upgrade())
}

/// Sampled heights on a regular XZ grid.
#[derive(Clone, Debug)]
pub struct HeightGrid {
    pub min_x: i32,
    pub min_z: i32,
    pub step: i32,
    pub nx: i32,
    pub nz: i32,
    pub heights: Vec<i32>,
    pub sea_level: i32,
}

impl HeightGrid {
    /// Samples `world_gen` on `[min_x, max_x] × [min_z, max_z]` every `step` blocks.
    #[must_use]
    pub fn sample(
        world_gen: &WorldGenerator,
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        step: i32,
    ) -> Self {
        let step = step.max(1);
        let nx = ((max_x - min_x) / step) + 1;
        let nz = ((max_z - min_z) / step) + 1;
        let mut heights = vec![64; (nx * nz) as usize];
        let sea_level = match world_gen {
            WorldGenerator::Noise(vanilla) => {
                let mut sampler = vanilla.surface_height_sampler();
                for iz in 0..nz {
                    for ix in 0..nx {
                        let x = min_x + ix * step;
                        let z = min_z + iz * step;
                        heights[(iz * nx + ix) as usize] = sampler.estimate_height(x, z);
                    }
                }
                vanilla.settings.sea_level
            }
            _ => {
                heights.fill(64);
                63
            }
        };
        Self {
            min_x,
            min_z,
            step,
            nx,
            nz,
            heights,
            sea_level,
        }
    }

    /// Builds a synthetic sloping grid (tests).
    #[must_use]
    pub fn synthetic_slope(
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        step: i32,
        base: i32,
        rise_x: i32,
        rise_z: i32,
    ) -> Self {
        let step = step.max(1);
        let nx = ((max_x - min_x) / step) + 1;
        let nz = ((max_z - min_z) / step) + 1;
        let mut heights = Vec::with_capacity((nx * nz) as usize);
        for iz in 0..nz {
            for ix in 0..nx {
                let y = base + ix * rise_x / nx.max(1) + iz * rise_z / nz.max(1);
                heights.push(y);
            }
        }
        Self {
            min_x,
            min_z,
            step,
            nx,
            nz,
            heights,
            sea_level: 63,
        }
    }

    /// Synthetic hillside with a 6-block-wide river along `river_z`.
    #[must_use]
    pub fn synthetic_river(
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        step: i32,
        base: i32,
        rise_x: i32,
        rise_z: i32,
        river_z: i32,
    ) -> Self {
        let step = step.max(1);
        let nx = ((max_x - min_x) / step) + 1;
        let nz = ((max_z - min_z) / step) + 1;
        let mut heights = Vec::with_capacity((nx * nz) as usize);
        for iz in 0..nz {
            for ix in 0..nx {
                let z = min_z + iz * step;
                let y = if (z - river_z).abs() <= 8 {
                    59
                } else {
                    base + ix * rise_x / nx.max(1) + iz * rise_z / nz.max(1)
                };
                heights.push(y);
            }
        }
        Self {
            min_x,
            min_z,
            step,
            nx,
            nz,
            heights,
            sea_level: 63,
        }
    }

    /// Steep V-shaped gorge with a river along `river_z`.
    #[must_use]
    pub fn synthetic_gorge(
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        step: i32,
        base: i32,
        river_z: i32,
    ) -> Self {
        let step = step.max(1);
        let nx = ((max_x - min_x) / step) + 1;
        let nz = ((max_z - min_z) / step) + 1;
        let mut heights = Vec::with_capacity((nx * nz) as usize);
        for iz in 0..nz {
            for _ix in 0..nx {
                let z = min_z + iz * step;
                let dist = (z - river_z).abs();
                let y = if dist <= 6 {
                    58
                } else {
                    (base + (dist - 6) * 4).min(base + 36)
                };
                heights.push(y);
            }
        }
        Self {
            min_x,
            min_z,
            step,
            nx,
            nz,
            heights,
            sea_level: 63,
        }
    }

    /// Synthetic coast: columns west of `shore_x` sit below sea level.
    #[must_use]
    pub fn synthetic_coast(
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        step: i32,
        land: i32,
        water: i32,
        shore_x: i32,
    ) -> Self {
        let step = step.max(1);
        let nx = ((max_x - min_x) / step) + 1;
        let nz = ((max_z - min_z) / step) + 1;
        let mut heights = Vec::with_capacity((nx * nz) as usize);
        for iz in 0..nz {
            for ix in 0..nx {
                let x = min_x + ix * step;
                let y = if x < shore_x {
                    water
                } else {
                    land + iz * 2 / nz.max(1)
                };
                heights.push(y);
            }
        }
        Self {
            min_x,
            min_z,
            step,
            nx,
            nz,
            heights,
            sea_level: 63,
        }
    }

    /// Wet marsh: shallow water pockets under a gentle slope, for stilt towns.
    #[must_use]
    pub fn synthetic_marsh(
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        step: i32,
        land: i32,
        water: i32,
    ) -> Self {
        let step = step.max(1);
        let nx = ((max_x - min_x) / step) + 1;
        let nz = ((max_z - min_z) / step) + 1;
        let mut heights = Vec::with_capacity((nx * nz) as usize);
        for iz in 0..nz {
            for ix in 0..nx {
                let x = min_x + ix * step;
                let z = min_z + iz * step;
                let rise = (ix + iz) * 2 / nx.max(1);
                let wet = ((x.wrapping_mul(7) + z.wrapping_mul(13)) as u32) % 5 < 4;
                heights.push(if wet {
                    water
                } else {
                    land.min(water + 2) + rise / 2
                });
            }
        }
        Self {
            min_x,
            min_z,
            step,
            nx,
            nz,
            heights,
            sea_level: 63,
        }
    }

    fn index(&self, ix: i32, iz: i32) -> Option<usize> {
        if ix < 0 || iz < 0 || ix >= self.nx || iz >= self.nz {
            return None;
        }
        Some((iz * self.nx + ix) as usize)
    }

    /// Nearest sample, or `None` if outside the grid.
    #[must_use]
    pub fn sample_at(&self, x: i32, z: i32) -> Option<i32> {
        let ix = (x - self.min_x).div_euclid(self.step);
        let iz = (z - self.min_z).div_euclid(self.step);
        self.index(ix, iz).map(|i| self.heights[i])
    }

    /// Bilinear height at any block in range; clamps to the edge.
    #[must_use]
    pub fn height(&self, x: i32, z: i32) -> i32 {
        let fx = x.saturating_sub(self.min_x).max(0);
        let fz = z.saturating_sub(self.min_z).max(0);
        let ix0 = (fx / self.step).min(self.nx - 1);
        let iz0 = (fz / self.step).min(self.nz - 1);
        let ix1 = (ix0 + 1).min(self.nx - 1);
        let iz1 = (iz0 + 1).min(self.nz - 1);
        let tx = fx - ix0 * self.step;
        let tz = fz - iz0 * self.step;
        let h00 = self.heights[self.index(ix0, iz0).unwrap_or(0)];
        let h10 = self.heights[self.index(ix1, iz0).unwrap_or(0)];
        let h01 = self.heights[self.index(ix0, iz1).unwrap_or(0)];
        let h11 = self.heights[self.index(ix1, iz1).unwrap_or(0)];
        let hx0 = h00 * (self.step - tx) + h10 * tx;
        let hx1 = h01 * (self.step - tx) + h11 * tx;
        (hx0 * (self.step - tz) + hx1 * tz) / (self.step * self.step).max(1)
    }

    /// Mean height inside `rect`.
    #[must_use]
    pub fn mean(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> i32 {
        let mut sum = 0i64;
        let mut n = 0i64;
        let mut z = min_z;
        while z <= max_z {
            let mut x = min_x;
            while x <= max_x {
                sum += i64::from(self.height(x, z));
                n += 1;
                x += self.step;
            }
            z += self.step;
        }
        if n == 0 { 64 } else { (sum / n) as i32 }
    }

    /// Height min/max of every block in `rect`. Lots are small; do not use on towns.
    #[must_use]
    pub fn rect_range(&self, rect: crate::geom::Rect) -> (i32, i32) {
        let mut lo = i32::MAX;
        let mut hi = i32::MIN;
        for z in rect.min_z..=rect.max_z {
            for x in rect.min_x..=rect.max_x {
                let h = self.height(x, z);
                lo = lo.min(h);
                hi = hi.max(h);
            }
        }
        if lo == i32::MAX { (64, 64) } else { (lo, hi) }
    }

    /// Height range of `rect`, including corners, center, and the sample grid.
    #[must_use]
    pub fn rect_relief(&self, rect: crate::geom::Rect) -> i32 {
        let (mut lo, mut hi) = self.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
        let (cx, cz) = rect.center();
        for (x, z) in [
            (rect.min_x, rect.min_z),
            (rect.max_x, rect.min_z),
            (rect.min_x, rect.max_z),
            (rect.max_x, rect.max_z),
            (cx, cz),
        ] {
            let h = self.height(x, z);
            lo = lo.min(h);
            hi = hi.max(h);
        }
        hi.saturating_sub(lo)
    }

    /// Score that prefers hillsides over pancake flats or cliffs.
    #[must_use]
    pub fn hillside_score(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> i32 {
        let (lo, hi) = self.range(min_x, min_z, max_x, max_z);
        let relief = hi.saturating_sub(lo);
        if (6..=16).contains(&relief) {
            16 + relief
        } else if relief < 6 {
            relief * 2
        } else {
            32 - (relief - 16).min(32)
        }
    }

    /// Height range inside `rect`.
    #[must_use]
    pub fn range(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> (i32, i32) {
        let mut lo = i32::MAX;
        let mut hi = i32::MIN;
        let mut z = min_z;
        while z <= max_z {
            let mut x = min_x;
            while x <= max_x {
                let h = self.height(x, z);
                lo = lo.min(h);
                hi = hi.max(h);
                x += self.step;
            }
            z += self.step;
        }
        if lo == i32::MAX { (64, 64) } else { (lo, hi) }
    }

    /// Dry enough to host a street or lot. One block of freeboard above sea.
    #[must_use]
    pub fn is_dry(&self, x: i32, z: i32) -> bool {
        self.height(x, z) > self.sea_level + 1
    }

    /// Water depth in blocks (`0` on dry land).
    #[must_use]
    pub fn water_depth(&self, x: i32, z: i32) -> i32 {
        (self.sea_level - self.height(x, z)).max(0)
    }

    /// Share of samples in `rect` that are dry, as 0..=100.
    #[must_use]
    pub fn dry_ratio(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> i32 {
        let mut dry = 0i32;
        let mut n = 0i32;
        let mut z = min_z;
        while z <= max_z {
            let mut x = min_x;
            while x <= max_x {
                if self.is_dry(x, z) {
                    dry += 1;
                }
                n += 1;
                x += self.step;
            }
            z += self.step;
        }
        if n == 0 { 100 } else { dry * 100 / n }
    }

    /// Whether every corner and the center of `rect` is dry.
    #[must_use]
    pub fn rect_is_dry(&self, rect: crate::geom::Rect) -> bool {
        let (cx, cz) = rect.center();
        self.is_dry(rect.min_x, rect.min_z)
            && self.is_dry(rect.max_x, rect.min_z)
            && self.is_dry(rect.min_x, rect.max_z)
            && self.is_dry(rect.max_x, rect.max_z)
            && self.is_dry(cx, cz)
            && self.dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z) >= 85
    }

    /// Dry enough to host a house, and not a cliff-to-water span that would
    /// sit on a one-block pillar. Lots terrace in 1–2 block bays, so more
    /// than [`MAX_LOT_RELIEF`] is split or rejected instead of graded flat.
    #[must_use]
    pub fn rect_is_buildable(&self, rect: crate::geom::Rect) -> bool {
        if !self.rect_is_dry(rect) {
            return false;
        }
        self.rect_relief(rect) <= MAX_LOT_RELIEF
    }

    /// Civic / POI pad: dry, and not a cliff. House lots use [`Self::rect_is_buildable`].
    ///
    /// Same gate master used for every lot: relief 12, or almost-all-dry when a
    /// riverbank interpolates a taller range than the building actually sits on.
    #[must_use]
    pub fn rect_is_poi_buildable(&self, rect: crate::geom::Rect) -> bool {
        if !self.rect_is_dry(rect) {
            return false;
        }
        let (lo, hi) = self.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
        if hi - lo <= 12 {
            return true;
        }
        self.dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z) >= 98
    }

    /// Wet-tolerant lot: posts can stand in shallow water, not a cliff.
    #[must_use]
    pub fn rect_is_stiltable(&self, rect: crate::geom::Rect) -> bool {
        let (lo, hi) = self.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
        if hi - lo > 10 {
            return false;
        }
        let (cx, cz) = rect.center();
        let depth = self
            .water_depth(rect.min_x, rect.min_z)
            .max(self.water_depth(rect.max_x, rect.min_z))
            .max(self.water_depth(rect.min_x, rect.max_z))
            .max(self.water_depth(rect.max_x, rect.max_z))
            .max(self.water_depth(cx, cz));
        depth <= 6
    }

    /// Highest sample in `rect`.
    #[must_use]
    pub fn peak(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> (i32, i32, i32) {
        let mut best = (min_x, min_z, i32::MIN);
        let mut z = min_z;
        while z <= max_z {
            let mut x = min_x;
            while x <= max_x {
                let h = self.height(x, z);
                if h > best.2 || (h == best.2 && (x, z) < (best.0, best.1)) {
                    best = (x, z, h);
                }
                x += self.step;
            }
            z += self.step;
        }
        best
    }
}
