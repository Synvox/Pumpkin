//! LOD-style AI throttling for hundred-entity sieges.
//!
//! Far / idle combatants skip most ticks. Path searches are capped per tick.
//! Target acquisition uses 16-block spatial buckets instead of scanning the
//! whole town. Packed full-fidelity AI, the live cylinder, and the ghost
//! rematerialise ring are derived at startup from the server's `view_distance`,
//! `simulation_distance`, and raid-entity tracking range.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use pumpkin_data::entity::EntityType;

use crate::faction::Faction;

/// Block size of one spatial bucket, and of one chunk.
pub const BUCKET: i32 = 16;
/// Blocks along one chunk edge. Matches vanilla / Pumpkin entity tracking.
pub const CHUNK_BLOCKS: f64 = 16.0;
/// Max `navigator.set_progress` calls the director will start this tick.
pub const DEFAULT_PATH_CAP: u32 = 48;
/// Follow / acquire radius in blocks. Roomier in-town streets (gap 4–5) need
/// this to see across a street and the next lot, not only a packed funnel.
pub const ACQUIRE_RANGE: f64 = 40.0;
/// Pillagers this close to a gate raise the town alarm.
pub const ALARM_RANGE: f64 = 48.0;
/// Idle civilians / guards farther than this from every player sleep.
pub const CIVILIAN_SLEEP_RANGE: f64 = 64.0;

/// Shipped `JavaConfig` until [`configure`] runs.
const DEFAULT_VIEW_CHUNKS: u32 = 16;
const DEFAULT_SIM_CHUNKS: u32 = 10;

static VIEW_CHUNKS: AtomicU32 = AtomicU32::new(DEFAULT_VIEW_CHUNKS);
static SIM_CHUNKS: AtomicU32 = AtomicU32::new(DEFAULT_SIM_CHUNKS);
static TRACK_CHUNKS: AtomicU32 = AtomicU32::new(0);

/// Sim / live / cull distances in blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodRanges {
    /// Packed full-AI cylinder. Strictly inside [`Self::live`].
    pub sim: f64,
    /// Client-visible entity cylinder. Ghost-in-view is counted inside this.
    pub live: f64,
    /// Ghosts rematerialise and vanish here, outside [`Self::live`].
    pub cull: f64,
}

/// Vanilla / Pumpkin tracker: a client gets a spawn packet only within
/// `min(view_distance, client_tracking_range)` chunks.
#[must_use]
pub fn client_visible_entity_range(view_distance: u8, tracking_chunks: u32) -> f64 {
    let view = u32::from(view_distance.max(1));
    f64::from(view.min(tracking_chunks.max(1))) * CHUNK_BLOCKS
}

/// Tracking range of bodies a raid ghost can become, in chunks.
///
/// Pumpkin's tracker uses this with the player's view distance:
/// `visible_blocks = min(tracking, view_distance) * 16`.
#[must_use]
pub fn raid_entity_tracking_chunks() -> u32 {
    [
        EntityType::PILLAGER,
        EntityType::VINDICATOR,
        EntityType::EVOKER,
        EntityType::RAVAGER,
        EntityType::WITCH,
        EntityType::VILLAGER,
        EntityType::IRON_GOLEM,
    ]
    .iter()
    .map(|ty| ty.client_tracking_range)
    .max()
    .unwrap_or(8)
}

/// Derive sim / live / cull from server view, simulation, and tracking.
///
/// Live is the client-visible entity range. Cull is one chunk past that, so a
/// ghost never pops in or vanishes where a joined client can see it. Packed
/// sim uses `simulation_distance`, kept strictly inside live.
#[must_use]
pub fn lod_ranges(view_distance: u8, simulation_distance: u8, tracking_chunks: u32) -> LodRanges {
    let visible = client_visible_entity_range(view_distance, tracking_chunks);
    let sim_cfg = f64::from(u32::from(simulation_distance.max(1))) * CHUNK_BLOCKS;
    let live = visible;
    let cull = live + CHUNK_BLOCKS;
    let sim = sim_cfg.min(live - CHUNK_BLOCKS).max(CHUNK_BLOCKS);
    LodRanges { sim, live, cull }
}

/// Install ranges from the running server's Java config and raid tracking.
pub fn configure(view_distance: u8, simulation_distance: u8, tracking_chunks: u32) {
    VIEW_CHUNKS.store(u32::from(view_distance.max(1)), Ordering::Relaxed);
    SIM_CHUNKS.store(u32::from(simulation_distance.max(1)), Ordering::Relaxed);
    TRACK_CHUNKS.store(tracking_chunks.max(1), Ordering::Relaxed);
}

fn configured_tracking() -> u32 {
    let stored = TRACK_CHUNKS.load(Ordering::Relaxed);
    if stored == 0 {
        raid_entity_tracking_chunks()
    } else {
        stored
    }
}

fn configured() -> LodRanges {
    lod_ranges(
        VIEW_CHUNKS.load(Ordering::Relaxed).min(u32::from(u8::MAX)) as u8,
        SIM_CHUNKS.load(Ordering::Relaxed).min(u32::from(u8::MAX)) as u8,
        configured_tracking(),
    )
}

/// Packed full-AI cylinder from the configured server distances.
#[must_use]
pub fn player_sim_range() -> f64 {
    configured().sim
}

/// Client-visible entity cylinder from the configured server distances.
#[must_use]
pub fn player_live_range() -> f64 {
    configured().live
}

/// Ghost rematerialise / vanish ring from the configured server distances.
#[must_use]
pub fn player_cull_range() -> f64 {
    configured().cull
}

/// Sim range for the configured army. Default (24) matches master.
#[must_use]
pub fn sim_range() -> f64 {
    if crate::army::army_size() >= crate::army::LARGE_ARMY {
        player_sim_range()
    } else {
        CIVILIAN_SLEEP_RANGE
    }
}

/// How often a combatant should run AI this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LodTier {
    /// In melee or shooting. Full rate.
    Combat,
    /// Town is alert, moving to post.
    Alert,
    /// Garrison idle.
    Idle,
    /// Unloaded / far from any fight or player.
    Far,
}

impl LodTier {
    #[must_use]
    pub const fn period(self) -> u32 {
        match self {
            Self::Combat => 1,
            Self::Alert => 2,
            Self::Idle => 8,
            Self::Far => 40,
        }
    }

    #[must_use]
    pub fn should_tick(self, entity_id: i32, tick: u32) -> bool {
        let period = self.period();
        let id = entity_id.unsigned_abs();
        tick % period == id % period
    }
}

/// Per-tick pathfinding budget shared by kingdom goals.
#[derive(Debug)]
pub struct PathBudget {
    remaining: AtomicU32,
    cap: u32,
}

impl PathBudget {
    #[must_use]
    pub const fn new(cap: u32) -> Self {
        Self {
            remaining: AtomicU32::new(cap),
            cap,
        }
    }

    pub fn reset(&self) {
        self.remaining.store(self.cap, Ordering::Relaxed);
    }

    /// Returns true if this search is allowed. Failed tries still consume a slot
    /// so a burst of failures cannot monopolize the tick.
    pub fn try_acquire(&self) -> bool {
        loop {
            let cur = self.remaining.load(Ordering::Relaxed);
            if cur == 0 {
                return false;
            }
            if self
                .remaining
                .compare_exchange_weak(cur, cur - 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                return true;
            }
        }
    }
}

/// One combatant as seen by cheap target acquisition.
#[derive(Clone, Debug)]
pub struct BucketEntry {
    pub entity_id: i32,
    pub x: f64,
    pub z: f64,
    pub faction: Faction,
    /// Routed bodies are still counted for morale; melee skips them so a
    /// column can push past a falling-back line.
    pub routed: bool,
}

impl BucketEntry {
    /// Squared horizontal distance to `(x, z)`.
    #[must_use]
    pub fn dist2(&self, x: f64, z: f64) -> f64 {
        let dx = self.x - x;
        let dz = self.z - z;
        dx * dx + dz * dz
    }

    /// True when this entry is within `range` blocks of `(x, z)`.
    #[must_use]
    pub fn within(&self, x: f64, z: f64, range: f64) -> bool {
        self.dist2(x, z) <= range * range
    }
}

/// 16×16 column buckets for O(k) neighbour queries.
#[derive(Clone, Debug, Default)]
pub struct SpatialBuckets {
    cells: HashMap<(i32, i32), Vec<BucketEntry>>,
}

impl SpatialBuckets {
    #[must_use]
    pub fn new() -> Self {
        Self {
            cells: HashMap::new(),
        }
    }

    /// Drop entries but keep bucket allocations for the next fill.
    pub fn clear(&mut self) {
        for list in self.cells.values_mut() {
            list.clear();
        }
    }

    pub fn insert(&mut self, entry: BucketEntry) {
        let key = bucket_key(entry.x, entry.z);
        self.cells.entry(key).or_default().push(entry);
    }

    /// Closest hostile in `range` blocks, or `None`.
    #[must_use]
    pub fn nearest_hostile(
        &self,
        x: f64,
        z: f64,
        faction: &Faction,
        range: f64,
    ) -> Option<&BucketEntry> {
        let range_sq = range * range;
        let cx = (x.floor() as i32).div_euclid(BUCKET);
        let cz = (z.floor() as i32).div_euclid(BUCKET);
        let reach = ((range / f64::from(BUCKET)).ceil() as i32).max(1);
        let mut best: Option<(&BucketEntry, f64)> = None;
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                let Some(list) = self.cells.get(&(cx + dx, cz + dz)) else {
                    continue;
                };
                for entry in list {
                    if entry.routed {
                        continue;
                    }
                    if !crate::faction::is_hostile(faction, &entry.faction) {
                        continue;
                    }
                    let ddx = entry.x - x;
                    let ddz = entry.z - z;
                    let d2 = ddx * ddx + ddz * ddz;
                    if d2 > range_sq {
                        continue;
                    }
                    if best.is_none_or(|(_, best_d)| d2 < best_d) {
                        best = Some((entry, d2));
                    }
                }
            }
        }
        best.map(|(e, _)| e)
    }

    /// Friends and foes of `side_is_pillager` inside `range` (morale crush).
    #[must_use]
    pub fn count_sides(&self, x: f64, z: f64, range: f64, side_is_pillager: bool) -> (u32, u32) {
        let range_sq = range * range;
        let cx = (x.floor() as i32).div_euclid(BUCKET);
        let cz = (z.floor() as i32).div_euclid(BUCKET);
        let reach = ((range / f64::from(BUCKET)).ceil() as i32).max(1);
        let mut friends = 0u32;
        let mut foes = 0u32;
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                let Some(list) = self.cells.get(&(cx + dx, cz + dz)) else {
                    continue;
                };
                for entry in list {
                    let ddx = entry.x - x;
                    let ddz = entry.z - z;
                    if ddx * ddx + ddz * ddz > range_sq {
                        continue;
                    }
                    match &entry.faction {
                        Faction::Neutral => {}
                        Faction::Pillager => {
                            if side_is_pillager {
                                friends += 1;
                            } else {
                                foes += 1;
                            }
                        }
                        Faction::Kingdom(_) => {
                            if side_is_pillager {
                                foes += 1;
                            } else {
                                friends += 1;
                            }
                        }
                    }
                }
            }
        }
        (friends, foes)
    }

    /// Any hostile within `range` (for alarm).
    #[must_use]
    pub fn any_hostile_near(&self, x: f64, z: f64, faction: &Faction, range: f64) -> bool {
        self.nearest_hostile(x, z, faction, range).is_some()
    }
}

#[must_use]
pub const fn bucket_key(x: f64, z: f64) -> (i32, i32) {
    (
        (x.floor() as i32).div_euclid(BUCKET),
        (z.floor() as i32).div_euclid(BUCKET),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faction::KingdomId;

    fn entry(id: i32, x: f64, z: f64, faction: Faction) -> BucketEntry {
        BucketEntry {
            entity_id: id,
            x,
            z,
            faction,
            routed: false,
        }
    }

    #[test]
    fn nearest_hostile_skips_routed_bodies() {
        let alder = Faction::Kingdom(KingdomId::new("alder"));
        let mut buckets = SpatialBuckets::new();
        buckets.insert(BucketEntry {
            entity_id: 1,
            x: 2.0,
            z: 0.0,
            faction: Faction::Pillager,
            routed: true,
        });
        buckets.insert(BucketEntry {
            entity_id: 2,
            x: 8.0,
            z: 0.0,
            faction: Faction::Pillager,
            routed: false,
        });
        let found = buckets.nearest_hostile(0.0, 0.0, &alder, 32.0).unwrap();
        assert_eq!(found.entity_id, 2);
    }

    #[test]
    fn buckets_find_nearest_hostile_not_ally() {
        let alder = Faction::Kingdom(KingdomId::new("alder"));
        let mut buckets = SpatialBuckets::new();
        buckets.insert(entry(1, 0.0, 0.0, alder.clone()));
        buckets.insert(entry(2, 8.0, 0.0, Faction::Pillager));
        buckets.insert(entry(3, 4.0, 0.0, alder.clone()));
        let found = buckets.nearest_hostile(0.0, 0.0, &alder, 32.0).unwrap();
        assert_eq!(found.entity_id, 2);
        assert!(buckets.nearest_hostile(0.0, 0.0, &alder, 4.0).is_none());
    }

    #[test]
    fn count_sides_matches_a_linear_scan() {
        let alder = Faction::Kingdom(KingdomId::new("alder"));
        let mut buckets = SpatialBuckets::new();
        buckets.insert(entry(1, 0.0, 0.0, Faction::Pillager));
        buckets.insert(entry(2, 4.0, 0.0, Faction::Pillager));
        buckets.insert(entry(3, 8.0, 0.0, alder.clone()));
        buckets.insert(entry(4, 80.0, 0.0, alder));
        let (friends, foes) = buckets.count_sides(0.0, 0.0, 16.0, true);
        assert_eq!(friends, 2);
        assert_eq!(foes, 1);
        buckets.clear();
        assert!(
            buckets
                .nearest_hostile(0.0, 0.0, &Faction::Pillager, 32.0)
                .is_none()
        );
    }

    #[test]
    fn path_budget_caps_and_resets() {
        let budget = PathBudget::new(2);
        assert!(budget.try_acquire());
        assert!(budget.try_acquire());
        assert!(!budget.try_acquire());
        budget.reset();
        assert!(budget.try_acquire());
    }

    #[test]
    fn lod_staggers_idle_ticks() {
        assert!(LodTier::Combat.should_tick(7, 100));
        assert!(!LodTier::Idle.should_tick(1, 0)); // 0 % 8 == 0, 1 % 8 == 1
        assert!(LodTier::Idle.should_tick(0, 8));
        assert!(LodTier::Alert.should_tick(2, 2));
        assert!(!LodTier::Alert.should_tick(2, 3));
        assert_eq!(LodTier::Far.period(), 40);
        assert_eq!(CIVILIAN_SLEEP_RANGE, 64.0);
    }

    #[test]
    fn lod_ranges_sit_outside_client_visible_entities() {
        let track = raid_entity_tracking_chunks();
        assert!(track > 0);
        for (view, sim) in [(16u8, 10u8), (10, 12), (32, 10)] {
            let ranges = lod_ranges(view, sim, track);
            let visible = client_visible_entity_range(view, track);
            assert!(
                ranges.cull > visible,
                "view={view} sim={sim} cull={} visible={visible}",
                ranges.cull
            );
            assert!(
                ranges.sim < ranges.live && ranges.live < ranges.cull,
                "view={view} sim={sim} sim={} live={} cull={}",
                ranges.sim,
                ranges.live,
                ranges.cull
            );
            assert!((visible - f64::from(u32::from(view).min(track)) * CHUNK_BLOCKS).abs() < 1e-9);
        }
        let tight = lod_ranges(16, 10, 8);
        let wide = lod_ranges(16, 10, 16);
        assert!(wide.cull > tight.cull);
        assert!(tight.cull > client_visible_entity_range(16, 8));
        assert!(wide.cull > client_visible_entity_range(16, 16));
    }

    #[test]
    fn bucket_entry_range_check_avoids_a_second_scan() {
        let e = entry(2, 8.0, 0.0, Faction::Pillager);
        assert!(e.within(0.0, 0.0, 16.0));
        assert!(!e.within(0.0, 0.0, 4.0));
        assert!((e.dist2(0.0, 0.0) - 64.0).abs() < f64::EPSILON);
    }
}
