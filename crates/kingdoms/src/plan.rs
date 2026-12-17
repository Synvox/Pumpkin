//! City-level plan: castle site, walls, roads, lots, farms.
//!
//! Pure function of `(seed, cell, height grid, palette)`. Cached by the decorator.
//! The tick never generates a plan: it reads memory/disk and queues misses.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};

use pumpkin_data::biome::Biome;
use pumpkin_world::biome::BiomeSupplier;
use pumpkin_world::generation::generator::WorldGenerator;
use pumpkin_world::generation::noise::router::multi_noise_sampler::MultiNoiseSampler;
use serde::{Deserialize, Serialize};

use crate::buildings::{BuildingKind, Lot};
use crate::castle::{
    CASTLE_MIN, CASTLE_SIZE, CastlePlan, paint_castle, paint_keep_forecourt, site_castle,
};
use crate::cells::{CellKind, Occupancy};
use crate::geom::{Dir, Rect, bresenham, rect_chebyshev_gap};
use crate::height::{HeightGrid, SAMPLE_STEP, world_gen_for};
use crate::info::{GateInfo, GateKind, RoadInfo, TownInfo};
use crate::palette::PaletteKind;
use crate::rng::TownRng;
use crate::scenes::{
    Scene, SceneKind, TREE_STRIP_MARGIN, force_lot, force_lot_poi, force_lot_spaced,
    paint_festival, paint_fish_market, paint_harbour_town, paint_scene_yards, paint_wind_sails,
    place_scenes, rect_hits_mill_sail, reset_slope_rejects, take_slope_rejects, try_lot,
    try_lot_spaced, water_body_ok,
};
use crate::town::{
    CELL_SIZE, TownPos, border_crossing, border_goal, town_containing, town_in_cell,
};

/// Pad around castle+town so hinterland farms, hamlets and camps fit
/// with a yard between settlements instead of wall-to-wall packing.
const HINTERLAND_PAD: i32 = 160;

/// Smallest civic pad that can hold cottages with [`Occupancy::LOT_CLEARANCE`].
const MIN_TOWN_WIDTH: i32 = 72;
const MIN_TOWN_DEPTH: i32 = 64;

/// Disk snapshot format. Bump when plan or scene layout changes so files
/// written by older code are not reused.
pub const PLAN_CACHE_VERSION: u32 = 51;

#[derive(Serialize, Deserialize)]
struct PlanCacheFile {
    version: u32,
    info: TownInfo,
}

/// Cached plans, keyed by seed + cell.
fn cache() -> &'static RwLock<HashMap<(u64, i32, i32), Arc<TownPlan>>> {
    static CACHE: OnceLock<RwLock<HashMap<(u64, i32, i32), Arc<TownPlan>>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Serializable snapshots so the director can tick before a full `TownPlan` is
/// rebuilt after a restart.
fn info_cache() -> &'static RwLock<HashMap<(u64, i32, i32), TownInfo>> {
    static CACHE: OnceLock<RwLock<HashMap<(u64, i32, i32), TownInfo>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn plans_dir() -> &'static RwLock<Option<PathBuf>> {
    static DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
    DIR.get_or_init(|| RwLock::new(None))
}

type CellKey = (u64, i32, i32);

struct PlanQueue {
    pending: HashSet<CellKey>,
    jobs: VecDeque<CellKey>,
}

impl PlanQueue {
    fn new() -> Self {
        Self {
            pending: HashSet::new(),
            jobs: VecDeque::new(),
        }
    }
}

fn queue() -> &'static (Mutex<PlanQueue>, Condvar) {
    static Q: OnceLock<(Mutex<PlanQueue>, Condvar)> = OnceLock::new();
    Q.get_or_init(|| (Mutex::new(PlanQueue::new()), Condvar::new()))
}

fn bind_plans_dir(dir: PathBuf) {
    *plans_dir()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(dir);
}

fn disk_path(seed: u64, cell_x: i32, cell_z: i32) -> Option<PathBuf> {
    let guard = plans_dir()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = guard.as_ref()?;
    Some(dir.join(format!("{seed}_{cell_x}_{cell_z}.json")))
}

fn persist_info(info: &TownInfo) {
    let Some(path) = disk_path(info.seed, info.cell[0], info.cell[1]) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = PlanCacheFile {
        version: PLAN_CACHE_VERSION,
        info: info.clone(),
    };
    let Ok(json) = serde_json::to_string_pretty(&file) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn parse_cache_file(bytes: &[u8], seed: u64) -> Option<TownInfo> {
    let file: PlanCacheFile = serde_json::from_slice(bytes).ok()?;
    if file.version != PLAN_CACHE_VERSION {
        return None;
    }
    if file.info.seed != seed {
        return None;
    }
    Some(file.info)
}

fn load_info_from_disk(seed: u64, cell_x: i32, cell_z: i32) -> Option<TownInfo> {
    let path = disk_path(seed, cell_x, cell_z)?;
    let bytes = std::fs::read(path).ok()?;
    let info = parse_cache_file(&bytes, seed)?;
    if info.cell != [cell_x, cell_z] {
        return None;
    }
    Some(info)
}

fn load_all_from_disk(seed: u64) {
    let dir = {
        let guard = plans_dir()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clone()
    };
    let Some(dir) = dir else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut loaded = 0u32;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Some(info) = parse_cache_file(&bytes, seed) else {
            continue;
        };
        let key = (info.seed, info.cell[0], info.cell[1]);
        info_cache()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, info);
        loaded += 1;
    }
    if loaded > 0 {
        tracing::info!(seed, loaded, "kingdoms loaded town-info cache");
    }
}

fn remember_plan(key: CellKey, plan: &Arc<TownPlan>) {
    let info = TownInfo::from_plan(plan);
    info_cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, info.clone());
    persist_info(&info);
}

fn ensure_worker() {
    static START: OnceLock<()> = OnceLock::new();
    START.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("kingdoms-plan".into())
            .spawn(plan_worker);
    });
}

fn plan_worker() {
    loop {
        let job = {
            let (lock, cond) = queue();
            let mut q = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            loop {
                if let Some(job) = q.jobs.pop_front() {
                    break job;
                }
                q = cond
                    .wait(q)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        let (seed, cell_x, cell_z) = job;
        if cached_plan(seed, cell_x, cell_z).is_some() {
            finish_job(job);
            continue;
        }
        if let Some(world_gen) = world_gen_for(seed) {
            let _ = plan_for(seed, cell_x, cell_z, &world_gen);
            tracing::info!(seed, cell_x, cell_z, "kingdoms plan ready");
        }
        finish_job(job);
    }
}

fn warmup_set() -> &'static Mutex<HashSet<CellKey>> {
    static SET: OnceLock<Mutex<HashSet<CellKey>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn finish_job(job: CellKey) {
    let (lock, _) = queue();
    let mut q = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    q.pending.remove(&job);
    drop(q);
    let mut warmup = warmup_set()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if warmup.remove(&job) && warmup.is_empty() {
        tracing::info!("kingdoms plan warmup done");
    }
}

/// Memory-only. Never generates.
#[must_use]
pub fn cached_plan(seed: u64, cell_x: i32, cell_z: i32) -> Option<Arc<TownPlan>> {
    cache()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(seed, cell_x, cell_z))
        .cloned()
}

/// Memory or disk `TownInfo`. Never generates a plan.
#[must_use]
pub fn cached_town_info(seed: u64, cell_x: i32, cell_z: i32) -> Option<TownInfo> {
    let cached = info_cache()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(seed, cell_x, cell_z))
        .cloned();
    if let Some(info) = cached {
        return Some(info);
    }
    if let Some(plan) = cached_plan(seed, cell_x, cell_z) {
        let info = TownInfo::from_plan(&plan);
        info_cache()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((seed, cell_x, cell_z), info.clone());
        return Some(info);
    }
    let info = load_info_from_disk(seed, cell_x, cell_z)?;
    info_cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((seed, cell_x, cell_z), info.clone());
    Some(info)
}

/// Snapshots already in the memory info cache for `seed`.
#[must_use]
pub fn cached_infos(seed: u64) -> Vec<TownInfo> {
    info_cache()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
        .filter(|info| info.seed == seed)
        .cloned()
        .collect()
}

/// Queue background generation. No-op if the full plan is already in memory.
pub fn request_plan(seed: u64, cell_x: i32, cell_z: i32) {
    if cached_plan(seed, cell_x, cell_z).is_some() {
        finish_job((seed, cell_x, cell_z));
        return;
    }
    ensure_worker();
    let job = (seed, cell_x, cell_z);
    let (lock, cond) = queue();
    let mut q = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if q.pending.insert(job) {
        q.jobs.push_back(job);
        cond.notify_one();
    }
}

/// Move a cell to the front of the plan queue so an HTTP attack on it
/// does not wait behind hinterland warmup cells. No-op if already generating.
pub fn prioritize_plan(seed: u64, cell_x: i32, cell_z: i32) {
    if cached_plan(seed, cell_x, cell_z).is_some()
        || cached_town_info(seed, cell_x, cell_z).is_some()
    {
        return;
    }
    ensure_worker();
    let job = (seed, cell_x, cell_z);
    let (lock, cond) = queue();
    let mut q = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if q.jobs.iter().any(|j| *j == job) {
        q.jobs.retain(|j| *j != job);
        q.jobs.push_front(job);
        cond.notify_one();
        return;
    }
    if q.pending.contains(&job) {
        return;
    }
    q.pending.insert(job);
    q.jobs.push_front(job);
    cond.notify_one();
}

fn warmup_cells(seed: u64, spawn_x: i32, spawn_z: i32, extra: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let spawn = town_containing(seed, spawn_x, spawn_z);
    let mut cells = HashSet::new();
    for dx in -1..=1 {
        for dz in -1..=1 {
            cells.insert((spawn.cell_x + dx, spawn.cell_z + dz));
            cells.insert((dx, dz));
        }
    }
    for &(cx, cz) in extra {
        cells.insert((cx, cz));
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            cells.insert((cx + dx, cz + dz));
        }
    }
    let mut out: Vec<(i32, i32)> = cells.into_iter().collect();
    out.sort_unstable();
    out
}

/// Bind the world folder, load disk snapshots, and queue spawn/front cells.
pub fn bind_and_warmup(
    seed: u64,
    world_root: PathBuf,
    spawn_x: i32,
    spawn_z: i32,
    extra: &[(i32, i32)],
) {
    bind_plans_dir(
        world_root
            .join("kingdoms-plans")
            .join(format!("v{PLAN_CACHE_VERSION}")),
    );
    load_all_from_disk(seed);
    let cells = warmup_cells(seed, spawn_x, spawn_z, extra);
    tracing::info!(
        seed,
        spawn_x,
        spawn_z,
        cells = cells.len(),
        "kingdoms plan warmup queued"
    );
    let mut pending = Vec::new();
    for (cx, cz) in cells {
        if cached_plan(seed, cx, cz).is_none() {
            pending.push((seed, cx, cz));
        }
    }
    if pending.is_empty() {
        tracing::info!("kingdoms plan warmup done");
        return;
    }
    warmup_set()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(pending.iter().copied());
    ensure_worker();
    for (seed, cx, cz) in pending {
        request_plan(seed, cx, cz);
    }
}

#[cfg(test)]
pub(crate) fn bind_plans_dir_for_test(dir: PathBuf) {
    bind_plans_dir(dir);
}

#[cfg(test)]
pub(crate) fn remember_plan_for_test(plan: Arc<TownPlan>) {
    let key = (plan.seed, plan.origin.cell_x, plan.origin.cell_z);
    cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, Arc::clone(&plan));
    remember_plan(key, &plan);
}

#[cfg(test)]
pub(crate) fn forget_memory_for_test(seed: u64, cell_x: i32, cell_z: i32) {
    let key = (seed, cell_x, cell_z);
    cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&key);
    info_cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&key);
}

/// Full planned town.
#[derive(Clone, Debug)]
pub struct TownPlan {
    pub seed: u64,
    pub origin: TownPos,
    pub palette: PaletteKind,
    pub bounds: Rect,
    pub castle: CastlePlan,
    pub market: Rect,
    /// Walled town rectangle (houses, streets, civic square).
    pub town: Rect,
    pub well: (i32, i32),
    /// Town-wall vertices, clockwise, not necessarily closed.
    pub town_wall: Vec<(i32, i32)>,
    pub gates: Vec<GateInfo>,
    pub town_towers: Vec<Rect>,
    pub roads: Vec<RoadInfo>,
    pub lots: Vec<Lot>,
    pub scenes: Vec<Scene>,
    pub occ: Occupancy,
    /// Road columns outside hinterland occupancy, used to stitch cell borders.
    pub border_roads: HashMap<(i32, i32), CellKind>,
    pub heights: HeightGrid,
    /// Spawn cell (0,0) is the royal capital of the seed.
    pub capital: bool,
    /// Capital or a coastal megacity: two-ring curtain, pomerium, fosse.
    pub walled_city: bool,
    /// House lots dropped because rotate/split could not get under 4-block relief.
    pub slope_rejects: u32,
}

impl TownPlan {
    /// Castle footprint in blocks. Must be at least 128×128.
    #[must_use]
    pub fn castle_footprint(&self) -> (i32, i32) {
        self.castle.footprint()
    }

    /// Scene covering `(x, z)`, if any.
    #[must_use]
    pub fn scene_at(&self, x: i32, z: i32) -> Option<Scene> {
        self.scenes
            .iter()
            .copied()
            .find(|scene| scene.rect.contains(x, z))
    }

    /// Whether any scene of `kind` covers this column.
    #[must_use]
    pub fn has_scene(&self, x: i32, z: i32, kind: SceneKind) -> bool {
        self.scenes
            .iter()
            .any(|scene| scene.kind == kind && scene.rect.contains(x, z))
    }

    /// True inside any scene footprint plus [`crate::scenes::scene_tree_margin`].
    /// Frontier and ruin yards take extra so hanging Features canopies do
    /// not float over the close-up crop.
    #[must_use]
    pub fn in_scene_yard(&self, x: i32, z: i32) -> bool {
        self.scenes.iter().any(|scene| {
            scene
                .rect
                .inflate(crate::scenes::scene_tree_margin(scene.kind))
                .contains(x, z)
        })
    }

    /// True within [`crate::scenes::BUILDING_TREE_MARGIN`] of a roofed lot.
    #[must_use]
    pub fn near_building(&self, x: i32, z: i32) -> bool {
        self.lots.iter().any(|lot| {
            !matches!(lot.kind, crate::buildings::BuildingKind::Stall)
                && lot
                    .rect
                    .inflate(crate::scenes::BUILDING_TREE_MARGIN)
                    .contains(x, z)
        })
    }

    /// Columns where feature trees and floating leaves are stripped: every
    /// scene yard, the walled town plus curtain/fosse, the market crop, and a
    /// keepout around lots. Planned orchard and garden timber is kept at stamp.
    #[must_use]
    pub fn strips_trees(&self, x: i32, z: i32) -> bool {
        self.in_scene_yard(x, z)
            || self.town.inflate(TREE_STRIP_MARGIN).contains(x, z)
            || self.market.inflate(16).contains(x, z)
            || self.near_building(x, z)
            || matches!(
                self.occ.kind(x, z),
                CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::CityDitch
                    | CellKind::Plaza
                    | CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
            )
    }

    /// Stable FNV-1a of occupancy, lots and scenes. Tests pin this next to
    /// [`PLAN_CACHE_VERSION`] so a layout change cannot ship on a stale cache.
    #[must_use]
    pub fn layout_fingerprint(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0100_0000_01b3;
        let mut hash = OFFSET;
        let mix = |hash: &mut u64, value: u64| {
            *hash ^= value;
            *hash = hash.wrapping_mul(PRIME);
        };
        let mix_i32 = |hash: &mut u64, value: i32| mix(hash, value as u32 as u64);
        mix(
            &mut hash,
            match self.palette {
                PaletteKind::Oak => 1,
                PaletteKind::Spruce => 2,
                PaletteKind::Sandstone => 3,
                PaletteKind::Mangrove => 4,
            },
        );
        mix_i32(&mut hash, self.origin.cell_x);
        mix_i32(&mut hash, self.origin.cell_z);
        mix_i32(&mut hash, self.bounds.min_x);
        mix_i32(&mut hash, self.bounds.min_z);
        mix_i32(&mut hash, self.bounds.max_x);
        mix_i32(&mut hash, self.bounds.max_z);
        mix_i32(&mut hash, self.town.min_x);
        mix_i32(&mut hash, self.town.min_z);
        mix_i32(&mut hash, self.town.max_x);
        mix_i32(&mut hash, self.town.max_z);
        mix_i32(&mut hash, self.market.min_x);
        mix_i32(&mut hash, self.market.min_z);
        mix_i32(&mut hash, self.market.max_x);
        mix_i32(&mut hash, self.market.max_z);
        mix(&mut hash, u64::from(self.walled_city));
        mix(&mut hash, self.lots.len() as u64);
        for lot in &self.lots {
            mix(&mut hash, lot.kind as u8 as u64);
            mix_i32(&mut hash, lot.rect.min_x);
            mix_i32(&mut hash, lot.rect.min_z);
            mix_i32(&mut hash, lot.rect.max_x);
            mix_i32(&mut hash, lot.rect.max_z);
        }
        mix(&mut hash, self.scenes.len() as u64);
        for scene in &self.scenes {
            mix(&mut hash, scene.kind as u8 as u64);
            mix_i32(&mut hash, scene.rect.min_x);
            mix_i32(&mut hash, scene.rect.min_z);
            mix_i32(&mut hash, scene.rect.max_x);
            mix_i32(&mut hash, scene.rect.max_z);
        }
        for z in self.bounds.min_z..=self.bounds.max_z {
            for x in self.bounds.min_x..=self.bounds.max_x {
                mix(&mut hash, u64::from(self.occ.kind(x, z) as u8));
            }
        }
        hash
    }
}

/// Returns the cached plan, building it from `world_gen` if needed.
#[must_use]
pub fn plan_for(seed: u64, cell_x: i32, cell_z: i32, world_gen: &WorldGenerator) -> Arc<TownPlan> {
    let key = (seed, cell_x, cell_z);
    if let Some(plan) = cache()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
    {
        return Arc::clone(plan);
    }
    let origin = town_in_cell(seed, cell_x, cell_z);
    let min_x = origin.cell_x * CELL_SIZE;
    let min_z = origin.cell_z * CELL_SIZE;
    let grid = HeightGrid::sample(
        world_gen,
        min_x,
        min_z,
        min_x + CELL_SIZE,
        min_z + CELL_SIZE,
        SAMPLE_STEP,
    );
    let palette = sample_palette(world_gen, origin.x, origin.z);
    let plan = Arc::new(build_plan(seed, origin, grid, palette));
    let mut write = cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    write.entry(key).or_insert_with(|| Arc::clone(&plan));
    let stored = Arc::clone(write.get(&key).unwrap_or(&plan));
    drop(write);
    remember_plan(key, &stored);
    stored
}

/// Builds or fetches a plan, using a registered generator when the cache misses.
///
/// Samples noise heights only. Does not generate or load chunks.
#[must_use]
pub fn plan_from_cache(seed: u64, cell_x: i32, cell_z: i32) -> Option<Arc<TownPlan>> {
    if let Some(plan) = cache()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(seed, cell_x, cell_z))
    {
        return Some(Arc::clone(plan));
    }
    let world_gen = world_gen_for(seed)?;
    Some(plan_for(seed, cell_x, cell_z, &world_gen))
}

/// Plan for the cell that contains `(block_x, block_z)`. Same as
/// [`plan_from_cache`] after mapping the column to its cell.
#[must_use]
pub fn plan_at(seed: u64, block_x: i32, block_z: i32) -> Option<Arc<TownPlan>> {
    let town = crate::town::town_containing(seed, block_x, block_z);
    plan_from_cache(seed, town.cell_x, town.cell_z)
}

/// Builds a plan from an already-sampled height grid (tests / pregen).
#[must_use]
pub fn build_plan(seed: u64, origin: TownPos, grid: HeightGrid, palette: PaletteKind) -> TownPlan {
    crate::buildings::with_lot_theme(palette.wfc_theme(), || {
        build_plan_inner(seed, origin, grid, palette)
    })
}

fn build_plan_inner(
    seed: u64,
    origin: TownPos,
    grid: HeightGrid,
    palette: PaletteKind,
) -> TownPlan {
    reset_slope_rejects();
    let mut rng = TownRng::salted(seed, origin.cell_x as u64, origin.cell_z as u64);
    let capital = origin.cell_x == 0 && origin.cell_z == 0;
    let castle_rect = site_castle(&grid, origin.x, origin.z, &mut rng, CASTLE_SIZE);
    let gate = downhill_town_dir(&grid, castle_rect);
    let inner_town = if palette.is_stilt() {
        town_beside(castle_rect, gate, 192, 168)
    } else {
        driest_town(&grid, castle_rect, gate, 132, 120)
    };
    let coastal = !capital && town_faces_water(&grid, inner_town, castle_rect);
    // Marsh hamlets always "face water"; a two-ring stone city plus jettied
    // infill turns every swamp into a WFC-stall. Palisade villages instead.
    let walled_city = (capital || coastal) && !palette.is_stilt();
    let town_rect = if palette.is_stilt() {
        grow_marsh_town(&grid, inner_town, castle_rect, gate)
    } else if walled_city || inner_town.width() < 120 || inner_town.depth() < 110 {
        // Hollow spruce towns were an 80-block strip. Grow those, not already
        // large hamlets (growing those swallowed thin country tracks).
        grow_lower_city(&grid, inner_town, castle_rect, gate)
    } else {
        inner_town
    };
    let town_rect = if palette.is_stilt() {
        town_rect
    } else {
        ensure_town_footprint(&grid, town_rect, castle_rect, gate)
    };
    let town_rect = if palette.is_stilt() || (town_rect.width() >= 120 && town_rect.depth() >= 110)
    {
        town_rect
    } else {
        // grow_lower_city follows the gate dir; a town that sits beside the
        // keep in another direction cannot expand that way. Inflate, then
        // clip the keep so spruce still gets a civic pad that fits houses.
        let away = town_away_dir(town_rect, castle_rect);
        let padded = clip_to_grid(&grid, town_rect.inflate(36));
        let grown = clip_off_castle(padded, castle_rect.inflate(4), away);
        if town_usable(grown) { grown } else { town_rect }
    };
    let inner_town = if palette.is_stilt() || (walled_city && town_usable(inner_town)) {
        inner_town
    } else {
        town_rect
    };
    let core = union(castle_rect.inflate(6), town_rect.inflate(18));
    let hinter = union(castle_rect, town_rect).inflate(HINTERLAND_PAD);
    let bounds = clip_to_grid(&grid, union(core, hinter));
    let mut occ = Occupancy::new(bounds);
    let castle = paint_castle(&mut occ, &grid, castle_rect, &mut rng, capital);
    paint_keep_forecourt(
        &mut occ,
        castle.inner,
        castle.keep,
        castle.hall,
        &castle.keep_masses,
    );

    let market = flattest_dry(&grid, inner_town, 28, 28);
    occ.fill(market, CellKind::Market, false);
    let well = market.center();
    occ.set(well.0, well.1, CellKind::Well, true);
    for dz in -1..=1 {
        for dx in -1..=1 {
            occ.set(well.0 + dx, well.1 + dz, CellKind::Well, true);
        }
    }

    let (mut town_wall, mut town_towers) =
        paint_town_wall(&mut occ, &grid, inner_town, castle_rect, gate);
    if walled_city {
        let (outer_wall, outer_towers) =
            paint_city_curtain(&mut occ, &grid, town_rect, castle_rect, gate);
        town_wall.extend(outer_wall);
        town_towers.extend(outer_towers);
    }
    if palette.is_stilt() {
        convert_stilt_palisade(&mut occ, town_rect);
        paint_stilt_palisade_ring(&mut occ, &grid, inner_town, castle_rect, gate);
    }
    let mut gate_pts = town_gates(town_rect, castle.gatehouse.center(), gate);
    let mut extra_gates = Vec::new();
    if walled_city {
        extra_gates.push(wall_gate(inner_town, gate));
        extra_gates.extend(side_gates(town_rect, gate));
        gate_pts.extend(extra_gates.iter().copied());
    }
    let mut gates = vec![
        GateInfo {
            kind: GateKind::Town,
            x: gate_pts[0].0,
            z: gate_pts[0].1,
            facing: gate_facing_out(town_rect, gate_pts[0].0, gate_pts[0].1),
        },
        GateInfo {
            kind: GateKind::Castle,
            x: gate_pts[1].0,
            z: gate_pts[1].1,
            facing: castle.gate_dir,
        },
    ];
    for &pt in &extra_gates {
        let inner = pt == wall_gate(inner_town, gate);
        let facing = if inner {
            gate_facing_out(inner_town, pt.0, pt.1)
        } else {
            gate_facing_out(town_rect, pt.0, pt.1)
        };
        gates.push(GateInfo {
            kind: GateKind::Town,
            x: pt.0,
            z: pt.1,
            facing,
        });
    }
    for gate_info in &gates {
        if gate_info.kind == GateKind::Castle {
            for dz in -2..=2 {
                for dx in -2..=2 {
                    occ.set(gate_info.x + dx, gate_info.z + dz, CellKind::TownGate, true);
                }
            }
        } else {
            punch_gatehouse(&mut occ, gate_info.x, gate_info.z, gate_info.facing);
        }
    }
    paint_gate_plazas(&mut occ, &gates);
    paint_fountain_ring(&mut occ, well, market);

    let waypoints = vec![well, castle.gatehouse.center(), gate_pts[0]];
    let mut roads = paint_roads(&mut occ, &grid, &waypoints);
    if walled_city {
        let inner_gate = wall_gate(inner_town, gate);
        roads.extend(paint_roads(&mut occ, &grid, &[well, inner_gate]));
    }
    let mut border_roads = HashMap::new();
    paint_outbound_roads(
        &mut occ,
        &mut border_roads,
        &grid,
        origin,
        seed,
        well,
        &gates,
        &mut roads,
        town_rect,
    );
    if walled_city {
        punch_road_gates(&mut occ, town_rect, &mut gates);
        paint_pomerium(&mut occ, town_rect);
        paint_city_ditch(&mut occ, town_rect, castle_rect, gate);
    }

    let civic = if walled_city && !palette.is_stilt() {
        inner_town
    } else {
        town_rect
    };
    let mut lots = place_lots(
        &mut occ, &grid, civic, market, &mut rng, seed, palette, false,
    );
    paint_street_infill(
        &mut occ, &grid, &mut lots, seed, civic, market, palette, &mut rng, false,
    );
    paint_civic_square(
        &mut occ, &grid, &mut lots, seed, market, inner_town, palette,
    );
    paint_hedges_and_gardens(&mut occ, town_rect);
    place_farms(&mut occ, &grid, inner_town, castle_rect, &mut rng);
    let mut scenes = place_scenes(
        &mut occ,
        &grid,
        castle_rect,
        town_rect,
        origin,
        &mut lots,
        seed,
        &mut rng,
        palette,
        walled_city,
    );
    if walled_city {
        let mut extra_rng = TownRng::salted(seed, 21, origin.cell_z as u64);
        place_lots_in(
            &mut occ,
            &grid,
            town_rect,
            market,
            &mut extra_rng,
            seed,
            palette,
            &mut lots,
            110,
        );
        paint_street_infill(
            &mut occ,
            &grid,
            &mut lots,
            seed,
            town_rect,
            market,
            palette,
            &mut extra_rng,
            true,
        );
        place_farms(&mut occ, &grid, town_rect, castle_rect, &mut extra_rng);
        if capital {
            paint_capital_districts(
                &mut occ,
                &grid,
                &mut lots,
                seed,
                inner_town,
                town_rect,
                market,
                castle_rect,
                gate,
                palette,
                &mut extra_rng,
                &mut scenes,
            );
        }
    }
    if palette.is_stilt() {
        let mut marsh_rng = TownRng::salted(seed, 21, origin.cell_z as u64);
        place_lots_in(
            &mut occ,
            &grid,
            town_rect,
            market,
            &mut marsh_rng,
            seed,
            palette,
            &mut lots,
            160,
        );
        paint_street_infill(
            &mut occ,
            &grid,
            &mut lots,
            seed,
            town_rect,
            market,
            palette,
            &mut marsh_rng,
            true,
        );
        paint_swamp_bailey(
            &mut occ,
            &grid,
            &castle,
            &mut lots,
            seed,
            palette,
            &mut marsh_rng,
        );
    }
    scenes.push(Scene {
        kind: SceneKind::Plaza,
        rect: market,
    });
    paint_festival(&mut occ, &mut lots, market, &mut scenes);
    paint_water_uses(&mut occ, &grid, bounds, castle_rect);
    if !palette.is_stilt() {
        paint_harbour_town(
            &mut occ,
            &grid,
            bounds,
            town_rect,
            &mut lots,
            seed,
            &mut rng,
            &mut scenes,
        );
    }
    paint_fish_market(&mut occ, &grid, &mut lots, seed, town_rect);
    if walled_city {
        paint_winding_lanes(
            &mut occ,
            &grid,
            inner_town,
            town_rect,
            castle_rect,
            &mut TownRng::salted(seed, 21, 3),
            &mut roads,
        );
        punch_road_gates(&mut occ, town_rect, &mut gates);
        pack_jettied_city(
            &mut occ,
            &grid,
            &mut lots,
            seed,
            town_rect,
            market,
            palette,
            &mut TownRng::salted(seed, 22, 4),
        );
        paint_pomerium(&mut occ, town_rect);
        paint_street_life(
            &mut occ,
            &grid,
            &mut lots,
            seed,
            town_rect,
            &mut TownRng::salted(seed, 24, 6),
        );
        paint_fish_market(&mut occ, &grid, &mut lots, seed, town_rect);
        paint_extramural(
            &mut occ,
            &grid,
            &mut lots,
            seed,
            town_rect,
            gate,
            &mut TownRng::salted(seed, 23, 5),
            &mut scenes,
        );
    }
    thicken_water_bridges(&mut occ, &grid);
    paint_scene_yards(&mut occ, &grid, &scenes);
    paint_poi_roads(&mut occ, &grid, &gates, &scenes, &mut roads);
    thicken_thin_roads(&mut occ, &grid);
    seal_wet_roads(&mut occ, &grid);
    smooth_road_stairs(&mut occ, &grid);
    crate::scenes::paint_farm_paddocks(&mut occ);
    prune_stray_field_walls(&mut occ);
    crate::scenes::evict_mill_disc_lots(&mut occ, &mut lots, &scenes);
    enforce_in_town_clearance(&mut occ, &mut lots, town_rect, &scenes);
    paint_wind_sails(&mut occ, &lots);
    break_steep_road_steps(&mut occ, &mut border_roads, &grid);
    prune_dangling_roads(&mut occ, &gates, &scenes, &mut roads);
    paint_outbound_roads(
        &mut occ,
        &mut border_roads,
        &grid,
        origin,
        seed,
        well,
        &gates,
        &mut roads,
        town_rect,
    );
    smooth_road_stairs(&mut occ, &grid);
    break_steep_road_steps(&mut occ, &mut border_roads, &grid);
    paint_boardwalks(&mut occ, &grid, &lots, town_rect, palette);
    break_steep_road_steps(&mut occ, &mut border_roads, &grid);
    if !palette.is_stilt() {
        widen_town_streets(&mut occ, &grid, town_rect, false);
    }
    prune_dangling_roads(&mut occ, &gates, &scenes, &mut roads);
    crate::scenes::paint_tree_keepout(&mut occ, &grid, &lots, market, town_rect);
    break_steep_road_steps(&mut occ, &mut border_roads, &grid);
    // Courtyard scenes and tree keepout run after `paint_castle`, so re-site
    // the plinth on leftover inner-bailey court, never on a keep spire.
    let mut castle = castle;
    castle.flag = crate::castle::site_flag_plinth(
        &mut occ,
        castle.inner,
        &castle.inner_ring.verts,
        castle.keep,
        castle.hall,
        castle.gatehouse,
        &castle.keep_masses,
    );

    debug_assert!(castle.bounds.width() >= CASTLE_MIN);
    debug_assert!(castle.bounds.depth() >= CASTLE_MIN);
    let _ = CASTLE_SIZE;

    shrink_lots_off_civic_towers(&occ, &mut lots);

    TownPlan {
        seed,
        origin,
        palette,
        bounds,
        castle,
        market,
        town: town_rect,
        well,
        town_wall,
        gates,
        town_towers,
        roads,
        lots,
        scenes,
        occ,
        border_roads,
        heights: grid,
        capital,
        walled_city,
        slope_rejects: take_slope_rejects(),
    }
}

fn sample_palette(world_gen: &WorldGenerator, x: i32, z: i32) -> PaletteKind {
    let WorldGenerator::Noise(vanilla) = world_gen else {
        return PaletteKind::Oak;
    };
    let mut sampler = MultiNoiseSampler::generate(&vanilla.base_router.multi_noise);
    let biome: &Biome = vanilla
        .biome_supplier
        .biome(x >> 2, 16, z >> 2, &mut sampler);
    PaletteKind::from_biome(biome)
}

fn downhill_town_dir(grid: &HeightGrid, castle: Rect) -> Dir {
    let (cx, cz) = castle.center();
    let dirs = [
        (
            Dir::South,
            grid.mean(cx - 40, castle.max_z + 8, cx + 40, castle.max_z + 80),
        ),
        (
            Dir::North,
            grid.mean(cx - 40, castle.min_z - 80, cx + 40, castle.min_z - 8),
        ),
        (
            Dir::East,
            grid.mean(castle.max_x + 8, cz - 40, castle.max_x + 80, cz + 40),
        ),
        (
            Dir::West,
            grid.mean(castle.min_x - 80, cz - 40, castle.min_x - 8, cz + 40),
        ),
    ];
    dirs.iter()
        .min_by_key(|(_, h)| *h)
        .map_or(Dir::South, |(d, _)| *d)
}

fn town_usable(rect: Rect) -> bool {
    rect.width() >= MIN_TOWN_WIDTH && rect.depth() >= MIN_TOWN_DEPTH
}

/// Castle on the hill, town on the downhill slope — never a clipped sliver.
fn ensure_town_footprint(grid: &HeightGrid, rect: Rect, castle: Rect, dir: Dir) -> Rect {
    let rect = clip_to_grid(grid, rect);
    if town_usable(rect) {
        return rect;
    }
    let w = rect.width().max(MIN_TOWN_WIDTH);
    let d = rect.depth().max(MIN_TOWN_DEPTH);
    let grown = clip_to_grid(
        grid,
        match dir {
            Dir::South => Rect::new(
                rect.min_x,
                rect.min_z,
                rect.min_x + w - 1,
                rect.min_z + d - 1,
            ),
            Dir::North => Rect::new(
                rect.min_x,
                rect.max_z - d + 1,
                rect.min_x + w - 1,
                rect.max_z,
            ),
            Dir::East => Rect::new(
                rect.min_x,
                rect.min_z,
                rect.min_x + w - 1,
                rect.min_z + d - 1,
            ),
            Dir::West => Rect::new(
                rect.max_x - w + 1,
                rect.min_z,
                rect.max_x,
                rect.min_z + d - 1,
            ),
        },
    );
    let clipped = clip_off_castle(grown, castle.inflate(4), dir);
    if town_usable(clipped) { clipped } else { grown }
}

fn driest_town(grid: &HeightGrid, castle: Rect, dir: Dir, w: i32, d: i32) -> Rect {
    let mut best = town_beside(castle, dir, w, d);
    let mut best_score = i32::MIN;
    for search_dir in Dir::ALL {
        for &(tw, td) in &[(w, d), (108, 96), (88, 80), (72, 64)] {
            for side in -4..=4 {
                for pull in 0..8 {
                    let rect = town_offset(castle, search_dir, tw, td, side * 16, pull * 12);
                    let dry = grid.dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                    if dry < 55 && search_dir != dir {
                        continue;
                    }
                    let mean = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                    let prefer_downhill = i32::from(search_dir == dir) * 8;
                    let hillside =
                        grid.hillside_score(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                    let score = dry * 12
                        + (mean - grid.sea_level).clamp(0, 30)
                        + prefer_downhill
                        + hillside / 8
                        - pull
                        - (w - tw) / 3;
                    if score > best_score {
                        best_score = score;
                        best = rect;
                    }
                }
            }
        }
    }
    let shrunk = shrink_to_dry(grid, best);
    if town_usable(shrunk) { shrunk } else { best }
}

fn town_away_dir(town: Rect, castle: Rect) -> Dir {
    let (tx, tz) = town.center();
    let (cx, cz) = castle.center();
    let dx = tx - cx;
    let dz = tz - cz;
    if dx.abs() >= dz.abs() {
        if dx >= 0 { Dir::East } else { Dir::West }
    } else if dz >= 0 {
        Dir::South
    } else {
        Dir::North
    }
}

/// Expand the civic town downhill and sideways into a walled lower city.
/// Does not grow toward the castle, so the outer ring can attach to the
/// same uphill flank without a wall between keep and market.
fn grow_lower_city(grid: &HeightGrid, town: Rect, castle: Rect, dir: Dir) -> Rect {
    let grown = match dir {
        Dir::South => Rect::new(
            town.min_x - 12,
            town.min_z,
            town.max_x + 12,
            town.max_z + 56,
        ),
        Dir::North => Rect::new(
            town.min_x - 12,
            town.min_z - 56,
            town.max_x + 12,
            town.max_z,
        ),
        Dir::East => Rect::new(
            town.min_x,
            town.min_z - 12,
            town.max_x + 56,
            town.max_z + 12,
        ),
        Dir::West => Rect::new(
            town.min_x - 56,
            town.min_z - 12,
            town.max_x,
            town.max_z + 12,
        ),
    };
    let grown = clip_off_castle(grown, castle.inflate(4), dir);
    let grown = clip_to_grid(grid, grown);
    // Leave a west corridor so island villages and west harbours stay outside town.
    let grown = if grown.min_x < town.min_x - 12 {
        let shift = (town.min_x - 12) - grown.min_x;
        Rect::new(
            town.min_x - 12,
            grown.min_z,
            grown.max_x + shift,
            grown.max_z,
        )
    } else {
        grown
    };
    let shrunk = shrink_to_dry(grid, grown);
    if town_usable(shrunk)
        && shrunk.width() > town.width() + 16
        && shrunk.depth() > town.depth() + 12
    {
        shrunk
    } else if town_usable(grown) {
        grown
    } else {
        town
    }
}

/// Marsh towns skip `shrink_to_dry`, which otherwise collapses every swamp
/// site to a 50-block dry strip.
fn grow_marsh_town(grid: &HeightGrid, town: Rect, castle: Rect, dir: Dir) -> Rect {
    let grown = match dir {
        Dir::South => Rect::new(
            town.min_x - 16,
            town.min_z,
            town.max_x + 16,
            town.max_z + 72,
        ),
        Dir::North => Rect::new(
            town.min_x - 16,
            town.min_z - 72,
            town.max_x + 16,
            town.max_z,
        ),
        Dir::East => Rect::new(
            town.min_x,
            town.min_z - 16,
            town.max_x + 72,
            town.max_z + 16,
        ),
        Dir::West => Rect::new(
            town.min_x - 72,
            town.min_z - 16,
            town.max_x,
            town.max_z + 16,
        ),
    };
    let grown = clip_off_castle(grown, castle.inflate(4), dir);
    clip_to_grid(grid, grown)
}

fn clip_off_castle(town: Rect, castle: Rect, dir: Dir) -> Rect {
    if !town.intersects(castle) {
        return town;
    }
    let clipped = match dir {
        Dir::South => Rect::new(
            town.min_x,
            castle.max_z.max(town.min_z),
            town.max_x,
            town.max_z,
        ),
        Dir::North => Rect::new(
            town.min_x,
            town.min_z,
            town.max_x,
            castle.min_z.min(town.max_z),
        ),
        Dir::East => Rect::new(
            castle.max_x.max(town.min_x),
            town.min_z,
            town.max_x,
            town.max_z,
        ),
        Dir::West => Rect::new(
            town.min_x,
            town.min_z,
            castle.min_x.min(town.max_x),
            town.max_z,
        ),
    };
    // A 4-block-wide remainder cannot hold houses. Keep the civic pad and let
    // occupancy skip castle cells instead.
    if town_usable(clipped) { clipped } else { town }
}

fn shrink_to_dry(grid: &HeightGrid, rect: Rect) -> Rect {
    let mut current = rect;
    for _ in 0..10 {
        if grid.dry_ratio(current.min_x, current.min_z, current.max_x, current.max_z) >= 78 {
            return current;
        }
        if current.width() < 56 || current.depth() < 48 {
            return current;
        }
        let north = grid.dry_ratio(
            current.min_x,
            current.min_z,
            current.max_x,
            current.min_z + 8,
        );
        let south = grid.dry_ratio(
            current.min_x,
            current.max_z - 8,
            current.max_x,
            current.max_z,
        );
        let west = grid.dry_ratio(
            current.min_x,
            current.min_z,
            current.min_x + 8,
            current.max_z,
        );
        let east = grid.dry_ratio(
            current.max_x - 8,
            current.min_z,
            current.max_x,
            current.max_z,
        );
        let worst = north.min(south).min(west).min(east);
        current = if worst == north {
            Rect::new(
                current.min_x,
                current.min_z + 8,
                current.max_x,
                current.max_z,
            )
        } else if worst == south {
            Rect::new(
                current.min_x,
                current.min_z,
                current.max_x,
                current.max_z - 8,
            )
        } else if worst == west {
            Rect::new(
                current.min_x + 8,
                current.min_z,
                current.max_x,
                current.max_z,
            )
        } else {
            Rect::new(
                current.min_x,
                current.min_z,
                current.max_x - 8,
                current.max_z,
            )
        };
    }
    current
}

fn town_offset(castle: Rect, dir: Dir, w: i32, d: i32, slide: i32, shift: i32) -> Rect {
    match dir {
        Dir::South => Rect::new(
            castle.min_x - 16 + slide,
            castle.max_z - 8 + shift,
            castle.min_x - 16 + slide + w,
            castle.max_z - 8 + shift + d,
        ),
        Dir::North => Rect::new(
            castle.min_x - 16 + slide,
            castle.min_z - d + 8 - shift,
            castle.min_x - 16 + slide + w,
            castle.min_z + 8 - shift,
        ),
        Dir::East => Rect::new(
            castle.max_x - 8 + shift,
            castle.min_z - 16 + slide,
            castle.max_x - 8 + shift + w,
            castle.min_z - 16 + slide + d,
        ),
        Dir::West => Rect::new(
            castle.min_x - w + 8 - shift,
            castle.min_z - 16 + slide,
            castle.min_x + 8 - shift,
            castle.min_z - 16 + slide + d,
        ),
    }
}

fn town_beside(castle: Rect, dir: Dir, w: i32, d: i32) -> Rect {
    match dir {
        Dir::South => Rect::new(
            castle.min_x - 16,
            castle.max_z - 8,
            castle.min_x - 16 + w,
            castle.max_z - 8 + d,
        ),
        Dir::North => Rect::new(
            castle.min_x - 16,
            castle.min_z - d + 8,
            castle.min_x - 16 + w,
            castle.min_z + 8,
        ),
        Dir::East => Rect::new(
            castle.max_x - 8,
            castle.min_z - 16,
            castle.max_x - 8 + w,
            castle.min_z - 16 + d,
        ),
        Dir::West => Rect::new(
            castle.min_x - w + 8,
            castle.min_z - 16,
            castle.min_x + 8,
            castle.min_z - 16 + d,
        ),
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect::new(
        a.min_x.min(b.min_x),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_z.max(b.max_z),
    )
}

fn clip_to_grid(grid: &HeightGrid, rect: Rect) -> Rect {
    let max_x = grid.min_x + (grid.nx - 1) * grid.step;
    let max_z = grid.min_z + (grid.nz - 1) * grid.step;
    Rect::new(
        rect.min_x.max(grid.min_x),
        rect.min_z.max(grid.min_z),
        rect.max_x.min(max_x),
        rect.max_z.min(max_z),
    )
}

fn paint_gate_plazas(occ: &mut Occupancy, gates: &[GateInfo]) {
    for gate in gates {
        if gate.kind != GateKind::Town {
            continue;
        }
        for dz in -6i32..=6 {
            for dx in -6i32..=6 {
                if dx.abs() <= 2 && dz.abs() <= 2 {
                    continue;
                }
                let x = gate.x + dx;
                let z = gate.z + dz;
                if matches!(
                    occ.kind(x, z),
                    CellKind::Empty | CellKind::Farm | CellKind::FarmEdge | CellKind::Green
                ) {
                    occ.set(x, z, CellKind::Plaza, true);
                }
            }
        }
    }
}

fn paint_civic_square(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    market: Rect,
    town: Rect,
    palette: PaletteKind,
) {
    let cobble = market.inflate(3);
    for z in cobble.min_z..=cobble.max_z {
        for x in cobble.min_x..=cobble.max_x {
            if !town.contains(x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Empty | CellKind::Farm | CellKind::FarmEdge | CellKind::Green
            ) {
                occ.set(x, z, CellKind::Plaza, true);
            }
        }
    }
    let (mx, mz) = market.center();
    let hall = Rect::new(mx - 7, market.min_z - 13, mx + 6, market.min_z - 2);
    evict_lots(occ, lots, hall);
    if !civic_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::TownHall,
        hall,
        Dir::South,
        town,
    ) {
        let west = Rect::new(market.min_x - 14, mz - 6, market.min_x - 2, mz + 5);
        evict_lots(occ, lots, west);
        let _ = civic_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::TownHall,
            west,
            Dir::East,
            town,
        );
    }
    paint_market_frontage(occ, grid, lots, seed, market, town, palette);
    if palette.is_desert() {
        let bazaar = Rect::new(
            market.max_x + 3,
            market.min_z + 2,
            market.max_x + 16,
            market.min_z + 13,
        );
        evict_lots(occ, lots, bazaar);
        let _ = civic_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Bazaar,
            bazaar,
            Dir::West,
            town,
        );
    }
    if palette.is_nordic() {
        let smoke = Rect::new(
            market.min_x - 10,
            market.min_z + 2,
            market.min_x - 3,
            market.min_z + 8,
        );
        evict_lots(occ, lots, smoke);
        let _ = civic_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Smokehouse,
            smoke,
            Dir::East,
            town,
        );
    }
    if palette.is_stilt() {
        let chapel = Rect::new(market.max_x + 3, mz - 4, market.max_x + 10, mz + 3);
        evict_lots(occ, lots, chapel);
        let _ = civic_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Chapel,
            chapel,
            Dir::West,
            town,
        );
        let fish = Rect::new(
            market.min_x - 12,
            market.max_z + 2,
            market.min_x - 3,
            market.max_z + 9,
        );
        evict_lots(occ, lots, fish);
        let _ = civic_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::FishMarket,
            fish,
            Dir::North,
            town,
        );
    }
    let mut stalls = 0;
    let mut z = market.min_z + 1;
    while z + 3 <= market.max_z && stalls < 18 {
        let mut x = market.min_x + 1;
        while x + 3 <= market.max_x && stalls < 18 {
            let rect = Rect::new(x, z, x + 3, z + 3);
            x += Occupancy::LOT_CLEARANCE + 4;
            if rect.inflate(2).contains(mx, mz) {
                continue;
            }
            if force_lot_spaced(occ, grid, lots, seed, BuildingKind::Stall, rect, Dir::South)
                .is_some()
            {
                stalls += 1;
            }
        }
        z += Occupancy::LOT_CLEARANCE + 4;
    }
}

/// Drop civic-tower cells from a house rect after a later curtain overwrites occupancy.
fn shrink_lots_off_civic_towers(occ: &Occupancy, lots: &mut [Lot]) {
    for lot in lots.iter_mut() {
        let r = lot.rect;
        let mut min_x = i32::MAX;
        let mut min_z = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_z = i32::MIN;
        let mut any = false;
        let mut hit_tower = false;
        for z in r.min_z..=r.max_z {
            for x in r.min_x..=r.max_x {
                let kind = occ.kind(x, z);
                if matches!(
                    kind,
                    CellKind::TownTower | CellKind::TownWall | CellKind::TownGate
                ) {
                    hit_tower = true;
                    continue;
                }
                if kind == CellKind::Building && occ.lot(x, z) == lot.id {
                    any = true;
                    min_x = min_x.min(x);
                    min_z = min_z.min(z);
                    max_x = max_x.max(x);
                    max_z = max_z.max(z);
                }
            }
        }
        if hit_tower && any {
            lot.rect = Rect::new(min_x, min_z, max_x, max_z);
        }
    }
}

fn enforce_in_town_clearance(
    occ: &mut Occupancy,
    lots: &mut Vec<Lot>,
    town: Rect,
    scenes: &[Scene],
) {
    let mut i = 0;
    while i < lots.len() {
        if !town.contains_rect(lots[i].rect)
            || scenes.iter().any(|scene| {
                matches!(
                    scene.kind,
                    SceneKind::Harbour | SceneKind::Shipyard | SceneKind::Riverside
                ) && scene.rect.intersects(lots[i].rect)
            })
        {
            i += 1;
            continue;
        }
        let rect = lots[i].rect;
        let clash = lots.iter().take(i).any(|other| {
            town.contains_rect(other.rect) && rect_chebyshev_gap(other.rect, rect) <= 0
        });
        if clash {
            lots.remove(i);
            for z in rect.min_z..=rect.max_z {
                for x in rect.min_x..=rect.max_x {
                    if occ.kind(x, z) == CellKind::Building {
                        occ.set(x, z, CellKind::Empty, true);
                    }
                }
            }
            continue;
        }
        i += 1;
    }
}

fn evict_lots(occ: &mut Occupancy, lots: &mut Vec<Lot>, rect: Rect) {
    let ids: Vec<u16> = lots
        .iter()
        .filter(|lot| lot.rect.intersects(rect) && lot.kind != BuildingKind::TownHall)
        .map(|lot| lot.id)
        .collect();
    if ids.is_empty() {
        return;
    }
    let gone: Vec<Rect> = lots
        .iter()
        .filter(|lot| ids.contains(&lot.id))
        .map(|lot| lot.rect)
        .collect();
    lots.retain(|lot| !ids.contains(&lot.id));
    for old in gone {
        for z in old.min_z..=old.max_z {
            for x in old.min_x..=old.max_x {
                occ.set(x, z, CellKind::Empty, true);
            }
        }
    }
}

fn civic_lot(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
    town: Rect,
) -> bool {
    if !town.contains(rect.min_x, rect.min_z) || !town.contains(rect.max_x, rect.max_z) {
        return false;
    }
    if !occ.building_clearance(rect, Occupancy::LOT_CLEARANCE)
        || lots
            .iter()
            .any(|lot| rect_chebyshev_gap(lot.rect, rect) < Occupancy::LOT_CLEARANCE)
    {
        return false;
    }
    force_lot_poi(occ, grid, lots, seed, kind, rect, facing).is_some()
}

fn paint_market_frontage(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    market: Rect,
    town: Rect,
    palette: PaletteKind,
) {
    let house = if palette == PaletteKind::Sandstone {
        BuildingKind::Townhouse
    } else if palette.is_stilt() {
        BuildingKind::StiltHouse
    } else if palette.is_nordic() {
        BuildingKind::Longhouse
    } else {
        BuildingKind::Timber
    };
    let (w, d) = house.size();
    let mut x = market.min_x;
    while x + w - 1 <= market.max_x {
        let north = Rect::new(x, market.min_z - d - 1, x + w - 1, market.min_z - 2);
        evict_lots(occ, lots, north);
        let _ = civic_lot(occ, grid, lots, seed, house, north, Dir::South, town);
        let south = Rect::new(x, market.max_z + 2, x + w - 1, market.max_z + d + 1);
        evict_lots(occ, lots, south);
        let _ = civic_lot(occ, grid, lots, seed, house, south, Dir::North, town);
        x += w + Occupancy::LOT_CLEARANCE;
    }
    let mut z = market.min_z;
    while z + w - 1 <= market.max_z {
        let west = Rect::new(market.min_x - d - 1, z, market.min_x - 2, z + w - 1);
        evict_lots(occ, lots, west);
        let _ = civic_lot(occ, grid, lots, seed, house, west, Dir::East, town);
        let east = Rect::new(market.max_x + 2, z, market.max_x + d + 1, z + w - 1);
        evict_lots(occ, lots, east);
        let _ = civic_lot(occ, grid, lots, seed, house, east, Dir::West, town);
        z += w + Occupancy::LOT_CLEARANCE;
    }
    // If a side sits against the town wall, drop a shallower row just inside
    // the square so the frontage still reads on every face.
    fill_inner_frontage(occ, grid, lots, seed, market, house, Dir::North);
    fill_inner_frontage(occ, grid, lots, seed, market, house, Dir::South);
    fill_inner_frontage(occ, grid, lots, seed, market, house, Dir::West);
    fill_inner_frontage(occ, grid, lots, seed, market, house, Dir::East);
}

fn fill_inner_frontage(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    market: Rect,
    house: BuildingKind,
    side: Dir,
) {
    if frontage_on_side(lots, market, side) {
        return;
    }
    let depth = 6;
    let along = 9;
    match side {
        Dir::North => {
            let mut x = market.min_x + 1;
            while x + along - 1 <= market.max_x {
                let rect = Rect::new(x, market.min_z, x + along - 1, market.min_z + depth - 1);
                let _ = force_lot_spaced(occ, grid, lots, seed, house, rect, Dir::South);
                x += along + Occupancy::LOT_CLEARANCE;
            }
        }
        Dir::South => {
            let mut x = market.min_x + 1;
            while x + along - 1 <= market.max_x {
                let rect = Rect::new(x, market.max_z - depth + 1, x + along - 1, market.max_z);
                let _ = force_lot_spaced(occ, grid, lots, seed, house, rect, Dir::North);
                x += along + Occupancy::LOT_CLEARANCE;
            }
        }
        Dir::West => {
            let mut z = market.min_z + 1;
            while z + along - 1 <= market.max_z {
                let rect = Rect::new(market.min_x, z, market.min_x + depth - 1, z + along - 1);
                let _ = force_lot_spaced(occ, grid, lots, seed, house, rect, Dir::East);
                z += along + Occupancy::LOT_CLEARANCE;
            }
        }
        Dir::East => {
            let mut z = market.min_z + 1;
            while z + along - 1 <= market.max_z {
                let rect = Rect::new(market.max_x - depth + 1, z, market.max_x, z + along - 1);
                let _ = force_lot_spaced(occ, grid, lots, seed, house, rect, Dir::West);
                z += along + Occupancy::LOT_CLEARANCE;
            }
        }
    }
}

fn frontage_on_side(lots: &[Lot], market: Rect, side: Dir) -> bool {
    lots.iter().any(|lot| {
        if !matches!(
            lot.kind,
            BuildingKind::Timber | BuildingKind::Townhouse | BuildingKind::TownHall
        ) {
            return false;
        }
        match side {
            Dir::North => {
                lot.rect.min_z <= market.min_z + 6
                    && lot.rect.max_z >= market.min_z - 16
                    && lot.rect.max_z <= market.min_z + 8
                    && lot.rect.max_x >= market.min_x
                    && lot.rect.min_x <= market.max_x
            }
            Dir::South => {
                lot.rect.max_z >= market.max_z - 6
                    && lot.rect.min_z <= market.max_z + 16
                    && lot.rect.min_z >= market.max_z - 8
                    && lot.rect.max_x >= market.min_x
                    && lot.rect.min_x <= market.max_x
            }
            Dir::West => {
                lot.rect.min_x <= market.min_x + 6
                    && lot.rect.max_x >= market.min_x - 16
                    && lot.rect.max_x <= market.min_x + 8
                    && lot.rect.max_z >= market.min_z
                    && lot.rect.min_z <= market.max_z
            }
            Dir::East => {
                lot.rect.max_x >= market.max_x - 6
                    && lot.rect.min_x <= market.max_x + 16
                    && lot.rect.min_x >= market.max_x - 8
                    && lot.rect.max_z >= market.min_z
                    && lot.rect.min_z <= market.max_z
            }
        }
    })
}

fn paint_hedges_and_gardens(occ: &mut Occupancy, town: Rect) {
    for z in town.min_z..=town.max_z {
        for x in town.min_x..=town.max_x {
            if occ.kind(x, z) != CellKind::Empty {
                continue;
            }
            let near_house = Dir::ALL.iter().any(|dir| {
                (2..=4).any(|s| occ.kind(x + dir.dx() * s, z + dir.dz() * s) == CellKind::Building)
            });
            if !near_house {
                continue;
            }
            let mix = (x.wrapping_mul(5) + z.wrapping_mul(11)).rem_euclid(6);
            if mix == 0 {
                occ.set(x, z, CellKind::Hedge, false);
            } else if mix <= 3 {
                occ.set(x, z, CellKind::Green, false);
            } else {
                occ.set(x, z, CellKind::Plaza, false);
            }
        }
    }
}

fn paint_fountain_ring(occ: &mut Occupancy, well: (i32, i32), market: Rect) {
    for dz in -4..=4 {
        for dx in -4..=4 {
            let x = well.0 + dx;
            let z = well.1 + dz;
            if !market.contains(x, z) {
                continue;
            }
            if dx.abs() <= 1 && dz.abs() <= 1 {
                continue;
            }
            let ring = dx.abs() + dz.abs() == 3 || (dx.abs() == 3 && dz.abs() == 3);
            if ring && matches!(occ.kind(x, z), CellKind::Market | CellKind::Empty) {
                occ.set(x, z, CellKind::Fountain, true);
            }
        }
    }
}

fn flattest_dry(grid: &HeightGrid, within: Rect, w: i32, d: i32) -> Rect {
    const FRONTAGE: i32 = 16;
    let origin_x = within.min_x + FRONTAGE;
    let origin_z = within.min_z + FRONTAGE;
    let mut best = Rect::new(origin_x, origin_z, origin_x + w - 1, origin_z + d - 1);
    let mut best_score = i32::MIN;
    let mut z = origin_z;
    while z + d <= within.max_z - FRONTAGE {
        let mut x = origin_x;
        while x + w <= within.max_x - FRONTAGE {
            let (lo, hi) = grid.range(x, z, x + w - 1, z + d - 1);
            if lo <= grid.sea_level + 1 {
                x += 8;
                continue;
            }
            let r = hi - lo;
            // Modest slope (2–8) beats a bowling green; cliffs still lose.
            let slope = match r {
                0 => 2,
                1..=8 => 12 + r,
                9..=14 => 20 - r,
                _ => 4 - r,
            };
            let score = slope * 8 - (x + z) / 64;
            if score > best_score || (score == best_score && (x, z) < (best.min_x, best.min_z)) {
                best_score = score;
                best = Rect::new(x, z, x + w - 1, z + d - 1);
            }
            x += 8;
        }
        z += 8;
    }
    best
}

/// Spacing between interval towers on the lower-city curtain.
const CITY_TOWER_SPACING: usize = 24;

/// True when the civic town or castle hinter sits on a real coast or a
/// large lake, so a non-capital harbour can still get the two-ring curtain.
/// `driest_town` pulls the civic rect inland, so a wet-fraction of the town
/// pad misses the sea; reuse the harbour lake/coast flood instead.
fn town_faces_water(grid: &HeightGrid, town: Rect, castle: Rect) -> bool {
    let search = union(town, castle).inflate(HINTERLAND_PAD);
    let mut z = search.min_z;
    while z <= search.max_z {
        let mut x = search.min_x;
        while x <= search.max_x {
            if !grid.is_dry(x, z) && water_body_ok(grid, search, x, z) {
                return true;
            }
            x += 24;
        }
        z += 24;
    }
    false
}

fn paint_street_life(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    rng: &mut TownRng,
) {
    let mut stalls = 0;
    let mut z = town.min_z + 4;
    while z + 3 <= town.max_z - 4 {
        let mut x = town.min_x + 4;
        while x + 3 <= town.max_x - 4 {
            if stalls >= 18 {
                break;
            }
            let sx = x + rng.gen_range(0, 2);
            let sz = z + rng.gen_range(0, 2);
            x += 8;
            if !matches!(
                occ.kind(sx, sz),
                CellKind::Road | CellKind::Plaza | CellKind::Empty | CellKind::Green
            ) {
                continue;
            }
            let facing = gate_facing_out(town, sx, sz);
            let rect = Rect::new(sx, sz, sx + 2, sz + 2);
            if try_lot_spaced(occ, grid, lots, seed, BuildingKind::Stall, rect, facing).is_some() {
                stalls += 1;
            }
        }
        z += 9;
    }
    let mut wells = 0;
    let mut z = town.min_z + 6;
    while z + 2 <= town.max_z - 6 {
        let mut x = town.min_x + 6;
        while x + 2 <= town.max_x - 6 {
            if wells >= 6 {
                break;
            }
            let wx = x;
            x += 11;
            if occ.kind(wx, z) != CellKind::Plaza {
                continue;
            }
            if Dir::ALL
                .iter()
                .any(|dir| occ.kind(wx + dir.dx(), z + dir.dz()) == CellKind::Well)
            {
                continue;
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let kind = occ.kind(wx + dx, z + dz);
                    if matches!(kind, CellKind::Plaza | CellKind::Empty | CellKind::Green) {
                        occ.set(wx + dx, z + dz, CellKind::Well, true);
                    }
                }
            }
            wells += 1;
        }
        z += 13;
    }
}

fn paint_town_wall(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    castle: Rect,
    gate: Dir,
) -> (Vec<(i32, i32)>, Vec<Rect>) {
    let wall = town.inflate(2);
    let verts = [
        (wall.min_x, wall.min_z),
        (wall.max_x, wall.min_z),
        (wall.max_x, wall.max_z),
        (wall.min_x, wall.max_z),
    ];
    for i in 0..4 {
        let a = verts[i];
        let b = verts[(i + 1) % 4];
        // Skip the side that attaches to the castle.
        let skip = match gate {
            Dir::South => a.1 == wall.min_z && b.1 == wall.min_z,
            Dir::North => a.1 == wall.max_z && b.1 == wall.max_z,
            Dir::East => a.0 == wall.min_x && b.0 == wall.min_x,
            Dir::West => a.0 == wall.max_x && b.0 == wall.max_x,
        };
        if skip {
            continue;
        }
        let line: Vec<(i32, i32)> = bresenham(a.0, a.1, b.0, b.1)
            .into_iter()
            .filter(|&(x, z)| grid.is_dry(x, z))
            .collect();
        occ.stroke(&line, 1, CellKind::TownWall, false);
    }
    let mut towers = Vec::new();
    for &(x, z) in &verts {
        if !castle.contains(x, z) && grid.is_dry(x, z) {
            let tower = Rect::new(x - 2, z - 2, x + 2, z + 2);
            towers.push(tower);
            for dz in -2..=2 {
                for dx in -2..=2 {
                    occ.set(x + dx, z + dz, CellKind::TownTower, false);
                }
            }
        }
    }
    (verts.to_vec(), towers)
}

/// Continuous lower-city curtain: thick, contour-following, no dry-filter gaps,
/// interval towers every ~24 blocks. Castle-facing side stays open so the keep
/// attaches to the civic town.
fn paint_city_curtain(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    castle: Rect,
    gate: Dir,
) -> (Vec<(i32, i32)>, Vec<Rect>) {
    let wall = town.inflate(2);
    let verts = [
        (wall.min_x, wall.min_z),
        (wall.max_x, wall.min_z),
        (wall.max_x, wall.max_z),
        (wall.min_x, wall.max_z),
    ];
    let mut ring = Vec::new();
    for i in 0..4 {
        let a = verts[i];
        let b = verts[(i + 1) % 4];
        let skip = match gate {
            Dir::South => a.1 == wall.min_z && b.1 == wall.min_z,
            Dir::North => a.1 == wall.max_z && b.1 == wall.max_z,
            Dir::East => a.0 == wall.min_x && b.0 == wall.min_x,
            Dir::West => a.0 == wall.max_x && b.0 == wall.max_x,
        };
        if skip {
            continue;
        }
        let line = contour_edge(grid, a, b);
        occ.stroke_square(&line, 1, CellKind::TownWall, false);
        ring.extend(line);
    }
    let mut towers = Vec::new();
    let mut i = 0;
    while i < ring.len() {
        let (x, z) = ring[i];
        if !castle.contains(x, z) && !occ.kind(x, z).is_castle() {
            towers.push(place_round_city_tower(occ, x, z));
        }
        i += CITY_TOWER_SPACING;
    }
    (verts.to_vec(), towers)
}

fn place_round_city_tower(occ: &mut Occupancy, x: i32, z: i32) -> Rect {
    let tower = Rect::new(x - 3, z - 3, x + 3, z + 3);
    for dz in -3..=3 {
        for dx in -3..=3 {
            if dx * dx + dz * dz > 10 {
                continue;
            }
            if occ.kind(x + dx, z + dz).is_castle() {
                continue;
            }
            occ.set(x + dx, z + dz, CellKind::TownTower, true);
        }
    }
    tower
}

fn paint_pomerium(occ: &mut Occupancy, town: Rect) {
    for z in town.min_z..=town.max_z {
        for x in town.min_x..=town.max_x {
            let d = (x - town.min_x)
                .min(town.max_x - x)
                .min(z - town.min_z)
                .min(town.max_z - z);
            if d > 2 {
                continue;
            }
            let kind = occ.kind(x, z);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Road
                        | CellKind::RoadStairN
                        | CellKind::RoadStairS
                        | CellKind::RoadStairE
                        | CellKind::RoadStairW
                        | CellKind::Bridge
                        | CellKind::Market
                        | CellKind::Well
                        | CellKind::Fountain
                        | CellKind::CathedralNave
                        | CellKind::CathedralTransept
                        | CellKind::CathedralChoir
                        | CellKind::CathedralTower
                        | CellKind::CathedralButtress
                        | CellKind::Grave
                        | CellKind::Arcade
                        | CellKind::Lychgate
                        | CellKind::Quay
                        | CellKind::Crane
                        | CellKind::Dock
                        | CellKind::Ship
                        | CellKind::Boat
                )
            {
                continue;
            }
            occ.set(x, z, CellKind::Plaza, true);
        }
    }
}

fn paint_city_ditch(occ: &mut Occupancy, town: Rect, castle: Rect, gate: Dir) {
    let wall = town.inflate(2);
    for z in wall.min_z - 4..=wall.max_z + 4 {
        for x in wall.min_x - 4..=wall.max_x + 4 {
            let skip = match gate {
                Dir::South => z < wall.min_z,
                Dir::North => z > wall.max_z,
                Dir::East => x < wall.min_x,
                Dir::West => x > wall.max_x,
            };
            if skip {
                continue;
            }
            if castle.contains(x, z) || occ.kind(x, z).is_castle() {
                continue;
            }
            let dx = if x < wall.min_x {
                wall.min_x - x
            } else if x > wall.max_x {
                x - wall.max_x
            } else {
                0
            };
            let dz = if z < wall.min_z {
                wall.min_z - z
            } else if z > wall.max_z {
                z - wall.max_z
            } else {
                0
            };
            let out = dx.max(dz);
            if !(1..=4).contains(&out) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
                    | CellKind::Bridge
                    | CellKind::Harbor
                    | CellKind::Quay
                    | CellKind::Dock
            ) {
                continue;
            }
            occ.set(x, z, CellKind::CityDitch, true);
        }
    }
}

fn contour_edge(grid: &HeightGrid, a: (i32, i32), b: (i32, i32)) -> Vec<(i32, i32)> {
    let dx = b.0 - a.0;
    let dz = b.1 - a.1;
    let len = dx.abs().max(dz.abs()).max(1);
    let along_x = dx.abs() >= dz.abs();
    let n = (len / 8).max(1);
    let mut samples = Vec::with_capacity((n as usize) + 1);
    for i in 0..=n {
        let x = a.0 + dx * i / n;
        let z = a.1 + dz * i / n;
        samples.push(contour_sample(grid, x, z, along_x));
    }
    let mut line = Vec::new();
    for window in samples.windows(2) {
        let mut seg = bresenham(window[0].0, window[0].1, window[1].0, window[1].1);
        if !line.is_empty() && !seg.is_empty() {
            seg.remove(0);
        }
        line.extend(seg);
    }
    line
}

fn contour_sample(grid: &HeightGrid, x: i32, z: i32, along_x: bool) -> (i32, i32) {
    let mut best = (x, z);
    let mut best_s = i32::MIN;
    for k in -5..=5 {
        let (nx, nz) = if along_x { (x, z + k) } else { (x + k, z) };
        let dry = i32::from(grid.is_dry(nx, nz)) * 24;
        let score = grid.height(nx, nz) + dry - k.abs();
        if score > best_s {
            best_s = score;
            best = (nx, nz);
        }
    }
    best
}

fn gate_facing_out(town: Rect, x: i32, z: i32) -> Dir {
    let wall = town.inflate(2);
    let dn = (z - wall.min_z).abs();
    let ds = (z - wall.max_z).abs();
    let dw = (x - wall.min_x).abs();
    let de = (x - wall.max_x).abs();
    let m = dn.min(ds).min(dw).min(de);
    if m == ds {
        Dir::South
    } else if m == dn {
        Dir::North
    } else if m == de {
        Dir::East
    } else {
        Dir::West
    }
}

fn punch_gatehouse(occ: &mut Occupancy, x: i32, z: i32, facing: Dir) {
    let (along_x, along_z) = match facing {
        Dir::North | Dir::South => (3, 2),
        Dir::East | Dir::West => (2, 3),
    };
    for dz in -along_z..=along_z {
        for dx in -along_x..=along_x {
            if occ.kind(x + dx, z + dz).is_castle() {
                continue;
            }
            occ.set(x + dx, z + dz, CellKind::TownGate, true);
        }
    }
    let (tx, tz) = match facing {
        Dir::North | Dir::South => (6, 0),
        Dir::East | Dir::West => (0, 6),
    };
    for &(ox, oz) in &[(tx, tz), (-tx, -tz)] {
        let _ = place_round_city_tower(occ, x + ox, z + oz);
    }
}

fn punch_road_gates(occ: &mut Occupancy, town: Rect, gates: &mut Vec<GateInfo>) {
    let wall = town.inflate(2);
    let band = wall.inflate(6);
    let mut hits = Vec::new();
    for z in band.min_z..=band.max_z {
        for x in band.min_x..=band.max_x {
            if !matches!(occ.kind(x, z), CellKind::TownWall | CellKind::TownTower) {
                continue;
            }
            let facing = gate_facing_out(town, x, z);
            let crosses = (1..=4)
                .any(|dist| is_road_kind(occ.kind(x + facing.dx() * dist, z + facing.dz() * dist)));
            if crosses {
                hits.push((x, z));
            }
        }
    }
    for &(x, z) in &hits {
        if gates
            .iter()
            .any(|g| (g.x - x).abs().max((g.z - z).abs()) < 16)
        {
            continue;
        }
        let facing = gate_facing_out(town, x, z);
        punch_gatehouse(occ, x, z, facing);
        gates.push(GateInfo {
            kind: GateKind::Town,
            x,
            z,
            facing,
        });
    }
}

fn town_gates(town: Rect, castle_gate: (i32, i32), dir: Dir) -> Vec<(i32, i32)> {
    vec![wall_gate(town, dir), castle_gate]
}

fn wall_gate(town: Rect, dir: Dir) -> (i32, i32) {
    let (cx, cz) = town.center();
    match dir {
        Dir::South => (cx, town.max_z + 2),
        Dir::North => (cx, town.min_z - 2),
        Dir::East => (town.max_x + 2, cz),
        Dir::West => (town.min_x - 2, cz),
    }
}

fn side_gates(town: Rect, dir: Dir) -> Vec<(i32, i32)> {
    let (cx, cz) = town.center();
    match dir {
        Dir::South | Dir::North => {
            vec![(town.min_x - 2, cz), (town.max_x + 2, cz)]
        }
        Dir::East | Dir::West => {
            vec![(cx, town.min_z - 2), (cx, town.max_z + 2)]
        }
    }
}

fn paint_roads(occ: &mut Occupancy, grid: &HeightGrid, waypoints: &[(i32, i32)]) -> Vec<RoadInfo> {
    let mut roads = Vec::new();
    let bounds = occ.bounds;
    let mut unused = HashMap::new();
    let mut push = |path: Vec<(i32, i32)>| {
        if let (Some(&first), Some(&last)) = (path.first(), path.last()) {
            paint_path(occ, &mut unused, grid, &path);
            roads.push(RoadInfo {
                from: [first.0, first.1],
                to: [last.0, last.1],
                points: path.iter().map(|&(x, z)| [x, z]).collect(),
            });
        }
    };
    for pair in waypoints.windows(2) {
        if let Some(path) = astar(grid, bounds, pair[0], pair[1]) {
            push(path);
        } else {
            push(bresenham(pair[0].0, pair[0].1, pair[1].0, pair[1].1));
        }
    }
    roads
}

fn paint_outbound_roads(
    occ: &mut Occupancy,
    overlay: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
    origin: TownPos,
    seed: u64,
    well: (i32, i32),
    gates: &[GateInfo],
    roads: &mut Vec<RoadInfo>,
    town: Rect,
) {
    let start = gates
        .iter()
        .find(|gate| gate.kind == GateKind::Town)
        .map_or(well, |gate| (gate.x, gate.z));
    for dir in Dir::ALL {
        let neighbor = town_in_cell(seed, origin.cell_x + dir.dx(), origin.cell_z + dir.dz());
        let crossing = border_crossing(seed, origin, neighbor);
        let goal = border_goal(origin, neighbor, crossing);
        let clipped = clip_to_grid(grid, Rect::new(goal.0, goal.1, goal.0, goal.1));
        let route_goal = (clipped.min_x, clipped.min_z);
        if (route_goal.0 - start.0).abs() + (route_goal.1 - start.1).abs() < 28 {
            continue;
        }
        let around = match dir {
            Dir::East => (town.max_x + 6, start.1),
            Dir::West => (town.min_x - 6, start.1),
            Dir::South => (start.0, town.max_z + 6),
            Dir::North => (start.0, town.min_z - 6),
        };
        let edge = match dir {
            Dir::East => (
                occ.bounds.max_x,
                start.1.clamp(occ.bounds.min_z, occ.bounds.max_z),
            ),
            Dir::West => (
                occ.bounds.min_x,
                start.1.clamp(occ.bounds.min_z, occ.bounds.max_z),
            ),
            Dir::South => (
                start.0.clamp(occ.bounds.min_x, occ.bounds.max_x),
                occ.bounds.max_z,
            ),
            Dir::North => (
                start.0.clamp(occ.bounds.min_x, occ.bounds.max_x),
                occ.bounds.min_z,
            ),
        };
        let hinter = clip_to_grid(
            grid,
            Rect::new(around.0, around.1, edge.0, edge.1).inflate(48),
        );
        let mid = (route_goal.0, edge.1);
        let leg_x = clip_to_grid(grid, Rect::new(edge.0, edge.1, mid.0, mid.1).inflate(24));
        let leg_z = clip_to_grid(
            grid,
            Rect::new(mid.0, mid.1, route_goal.0, route_goal.1).inflate(24),
        );
        // Gate → hinterland edge stays inside occupancy; edge → cell border is
        // two short country legs so A* cannot starve on a 2k-block diagonal.
        // Paint whatever A* found, then always stamp the hashed crossing so
        // neighbouring cells meet even when terrain blocks a full walk.
        let inner = walk_astar_budget(Some(occ), grid, hinter, around, edge, 80_000)
            .unwrap_or_else(|| vec![edge]);
        let leg1 = walk_astar_budget_dh(None, grid, leg_x, edge, mid, 40_000, 4, &[])
            .unwrap_or_else(|| vec![edge]);
        let leg2 = walk_astar_budget_dh(None, grid, leg_z, mid, route_goal, 40_000, 4, &[])
            .unwrap_or_else(|| vec![mid]);
        let mut tail = leg1;
        if let Some(&first) = leg2.first()
            && first == *tail.last().unwrap_or(&mid)
        {
            tail.extend(leg2.into_iter().skip(1));
        } else {
            tail.extend(leg2);
        }
        let mut path = inner;
        if let Some(&first_tail) = tail.first()
            && first_tail == *path.last().unwrap_or(&edge)
        {
            path.extend(tail.into_iter().skip(1));
        } else {
            path.extend(tail);
        }
        if path.len() >= 2 {
            paint_wide_path(occ, overlay, grid, &path, true, &[]);
        }
        for dz in -1..=1 {
            for dx in -1..=1 {
                if !terrain_allows_road(grid, goal.0 + dx, goal.1 + dz) {
                    continue;
                }
                stamp_country_road_cell(
                    occ,
                    overlay,
                    grid,
                    goal.0 + dx,
                    goal.1 + dz,
                    CellKind::Road,
                );
            }
        }
        if let (Some(&first), Some(&last)) = (path.first(), path.last()) {
            roads.push(RoadInfo {
                from: [first.0, first.1],
                to: [last.0, last.1],
                points: path.iter().map(|&(x, z)| [x, z]).collect(),
            });
        }
    }
    overlay_follow_terrain(overlay, grid);
}

fn paint_poi_roads(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    gates: &[GateInfo],
    scenes: &[Scene],
    roads: &mut Vec<RoadInfo>,
) {
    let mut overlay = HashMap::new();
    let kinds = [
        SceneKind::RoadsideInn,
        SceneKind::TollBridge,
        SceneKind::RuinedAbbey,
        SceneKind::CastleRuin,
        SceneKind::RuinedCastle,
        SceneKind::PillagerStronghold,
        SceneKind::WalledMarket,
        SceneKind::MillHamlet,
        SceneKind::Beacon,
        SceneKind::Quarry,
        SceneKind::Monastery,
        SceneKind::HuntingLodge,
        SceneKind::Manor,
        SceneKind::RidgeMill,
        SceneKind::PilgrimChapel,
        SceneKind::CathedralCity,
        SceneKind::MountainFortress,
        SceneKind::BanditWarCamp,
    ];
    for scene in scenes.iter().filter(|scene| kinds.contains(&scene.kind)) {
        let (cx, cz) = scene.rect.center();
        let Some(goal) = nearest_town_gate(gates, (cx, cz)) else {
            continue;
        };
        let Some(start) = poi_road_anchor(occ, grid, scene, goal) else {
            continue;
        };
        if (start.0 - goal.0).abs() + (start.1 - goal.1).abs() < 16 {
            continue;
        }
        let search = clip_to_grid(
            grid,
            Rect::new(start.0, start.1, goal.0, goal.1).inflate(160),
        );
        let avoid: Vec<Rect> = scenes
            .iter()
            .filter(|other| other.rect != scene.rect && kinds.contains(&other.kind))
            .map(|other| other.rect)
            .collect();
        let Some(path) =
            walk_astar_budget_dh(Some(occ), grid, search, start, goal, 80_000, 4, &avoid)
        else {
            continue;
        };
        if path.len() < 8 {
            continue;
        }
        if path
            .last()
            .is_none_or(|p| (p.0 - goal.0).abs() + (p.1 - goal.1).abs() > 16)
        {
            continue;
        }
        if let (Some(&first), Some(&last)) = (path.first(), path.last()) {
            paint_country_path_avoiding(occ, &mut overlay, grid, &path, &avoid);
            place_roadside_markers(occ, grid, &path);
            roads.push(RoadInfo {
                from: [first.0, first.1],
                to: [last.0, last.1],
                points: path.iter().map(|&(x, z)| [x, z]).collect(),
            });
        }
    }
}

fn poi_road_anchor(
    occ: &Occupancy,
    grid: &HeightGrid,
    scene: &Scene,
    goal: (i32, i32),
) -> Option<(i32, i32)> {
    let mut best: Option<(i32, i32)> = None;
    let mut best_key = (i32::MAX, i32::MAX, i32::MAX);
    for z in scene.rect.min_z..=scene.rect.max_z {
        for x in scene.rect.min_x..=scene.rect.max_x {
            if !grid.is_dry(x, z) || occ.kind(x, z).is_castle() {
                continue;
            }
            let road = occ.kind(x, z).is_walkable_road();
            if !road && road_blocked(occ, x, z) {
                continue;
            }
            let on_edge = x == scene.rect.min_x
                || x == scene.rect.max_x
                || z == scene.rect.min_z
                || z == scene.rect.max_z;
            let dist = (x - goal.0).abs() + (z - goal.1).abs();
            let key = (i32::from(!road), i32::from(!on_edge), dist);
            if key < best_key {
                best_key = key;
                best = Some((x, z));
            }
        }
    }
    best
}

fn nearest_town_gate(gates: &[GateInfo], start: (i32, i32)) -> Option<(i32, i32)> {
    gates
        .iter()
        .filter(|gate| gate.kind == GateKind::Town)
        .map(|gate| (gate.x, gate.z))
        .min_by_key(|&(x, z)| (x - start.0).abs() + (z - start.1).abs())
}

fn paint_country_path_avoiding(
    occ: &mut Occupancy,
    overlay: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
    path: &[(i32, i32)],
    avoid: &[Rect],
) {
    paint_wide_path(occ, overlay, grid, path, true, avoid);
}

fn place_roadside_markers(occ: &mut Occupancy, grid: &HeightGrid, path: &[(i32, i32)]) {
    for (i, &(x, z)) in path.iter().enumerate() {
        if i % 42 != 21 {
            continue;
        }
        for dir in Dir::ALL {
            let nx = x + dir.dx() * 2;
            let nz = z + dir.dz() * 2;
            if !grid.is_dry(nx, nz) {
                continue;
            }
            let kind = occ.kind(nx, nz);
            if matches!(kind, CellKind::Empty | CellKind::Green | CellKind::Farm) {
                let high = grid.height(nx, nz) >= grid.height(x, z)
                    && Dir::ALL
                        .iter()
                        .all(|n| grid.height(nx + n.dx(), nz + n.dz()) <= grid.height(nx, nz));
                if high && i % 84 == 21 {
                    paint_roadside_beacon(occ, nx, nz);
                } else {
                    occ.set(nx, nz, CellKind::Shrine, true);
                }
                break;
            }
        }
    }
}

fn paint_roadside_beacon(occ: &mut Occupancy, x: i32, z: i32) {
    let pad = Rect::new(x - 1, z - 1, x + 1, z + 1);
    let mut clear = true;
    for zz in pad.min_z..=pad.max_z {
        for xx in pad.min_x..=pad.max_x {
            if !occ.bounds.contains(xx, zz) {
                clear = false;
                break;
            }
            if !matches!(
                occ.kind(xx, zz),
                CellKind::Empty | CellKind::Green | CellKind::Farm | CellKind::FarmEdge
            ) {
                clear = false;
                break;
            }
        }
    }
    if clear {
        occ.fill(pad, CellKind::Beacon, true);
    } else {
        occ.set(x, z, CellKind::Beacon, true);
    }
}

fn paint_path(
    occ: &mut Occupancy,
    overlay: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
    path: &[(i32, i32)],
) {
    paint_wide_path(occ, overlay, grid, path, false, &[]);
}

/// 3-wide terrain-following strip. Skips cells that drop more than two
/// blocks off the centreline so we never paint a cliff face as road.
fn paint_wide_path(
    occ: &mut Occupancy,
    overlay: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
    path: &[(i32, i32)],
    country: bool,
    avoid: &[Rect],
) {
    let stamp = |occ: &mut Occupancy,
                 overlay: &mut HashMap<(i32, i32), CellKind>,
                 x: i32,
                 z: i32,
                 kind: CellKind| {
        if avoid.iter().any(|rect| rect.contains(x, z)) {
            return;
        }
        if country {
            stamp_country_road_cell(occ, overlay, grid, x, z, kind);
        } else {
            stamp_road_cell(occ, overlay, grid, x, z, kind);
        }
    };
    for window in path.windows(2) {
        let (x, z) = window[0];
        let (nx, nz) = window[1];
        let (px, pz) = if nx == x { (1, 0) } else { (0, 1) };
        let dh = grid.height(nx, nz) - grid.height(x, z);
        if dh.abs() > 4 {
            continue;
        }
        let stair = stair_kind(x, z, nx, nz);
        let centre_h = grid.height(x, z);
        for o in -1..=1 {
            let rx = x + px * o;
            let rz = z + pz * o;
            let local = (grid.height(rx, rz) - centre_h).abs();
            if local > 4 {
                continue;
            }
            let kind = if dh.abs() >= 2 || local >= 2 {
                stair
            } else {
                CellKind::Road
            };
            stamp(occ, overlay, rx, rz, kind);
        }
    }
    if let Some(&(x, z)) = path.last() {
        let (px, pz) = path
            .get(path.len().saturating_sub(2))
            .map_or((1, 0), |&(px, _pz)| if x == px { (1, 0) } else { (0, 1) });
        let centre_h = grid.height(x, z);
        for o in -1..=1 {
            let rx = x + px * o;
            let rz = z + pz * o;
            if (grid.height(rx, rz) - centre_h).abs() > 2 {
                continue;
            }
            stamp(occ, overlay, rx, rz, CellKind::Road);
        }
    }
}

fn overlay_follow_terrain(overlay: &mut HashMap<(i32, i32), CellKind>, grid: &HeightGrid) {
    let cells: Vec<_> = overlay.keys().copied().collect();
    for (x, z) in cells {
        let Some(&kind) = overlay.get(&(x, z)) else {
            continue;
        };
        if matches!(
            kind,
            CellKind::Bridge | CellKind::Ford | CellKind::TownGate | CellKind::CastleGate
        ) {
            continue;
        }
        let h = grid.height(x, z);
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            if !overlay.contains_key(&(nx, nz)) {
                continue;
            }
            let dh = grid.height(nx, nz) - h;
            if dh.abs() >= 2 {
                overlay.insert((x, z), stair_kind(x, z, nx, nz));
                break;
            }
        }
    }
}

fn stair_kind(x: i32, z: i32, nx: i32, nz: i32) -> CellKind {
    if nx > x {
        CellKind::RoadStairE
    } else if nx < x {
        CellKind::RoadStairW
    } else if nz > z {
        CellKind::RoadStairS
    } else {
        CellKind::RoadStairN
    }
}

fn smooth_road_stairs(occ: &mut Occupancy, grid: &HeightGrid) {
    let bounds = occ.bounds;
    let mut updates = Vec::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if !occ.kind(x, z).is_road_surface() {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::TownGate
                    | CellKind::CastleGate
                    | CellKind::PalisadeGate
                    | CellKind::Bridge
                    | CellKind::Ford
            ) {
                continue;
            }
            let h = grid.height(x, z);
            let mut stair = None;
            for dir in Dir::ALL {
                let nx = x + dir.dx();
                let nz = z + dir.dz();
                if !occ.kind(nx, nz).is_road_surface() {
                    continue;
                }
                let dh = grid.height(nx, nz) - h;
                if dh >= 2 {
                    stair = Some(stair_kind(x, z, nx, nz));
                    break;
                }
            }
            if let Some(kind) = stair
                && !is_road_stair(occ.kind(x, z))
            {
                updates.push((x, z, kind));
            }
        }
    }
    for (x, z, kind) in updates {
        occ.set(x, z, kind, true);
    }
}

fn is_road_stair(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::RoadStairN | CellKind::RoadStairS | CellKind::RoadStairE | CellKind::RoadStairW
    )
}

fn is_gate_surface(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::TownGate | CellKind::CastleGate | CellKind::PalisadeGate
    )
}

fn road_cell_kind(
    occ: &Occupancy,
    border_roads: &HashMap<(i32, i32), CellKind>,
    x: i32,
    z: i32,
) -> CellKind {
    let kind = occ.kind(x, z);
    if kind == CellKind::Empty {
        border_roads
            .get(&(x, z))
            .copied()
            .unwrap_or(CellKind::Empty)
    } else {
        kind
    }
}

/// Drop road cells that sit a two-plus-block cliff away from a neighbour so a
/// player never has to jump. Gates stay; dangling leftovers are pruned later.
fn break_steep_road_steps(
    occ: &mut Occupancy,
    border_roads: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
) {
    let bounds = occ.bounds;
    let mut drop = Vec::new();
    let mut cells: HashSet<(i32, i32)> = HashSet::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if road_cell_kind(occ, border_roads, x, z).is_road_surface() {
                cells.insert((x, z));
            }
        }
    }
    for &(x, z) in border_roads.keys() {
        if road_cell_kind(occ, border_roads, x, z).is_road_surface() {
            cells.insert((x, z));
        }
    }
    for (x, z) in cells {
        let kind = road_cell_kind(occ, border_roads, x, z);
        if !kind.is_road_surface() || is_gate_surface(kind) {
            continue;
        }
        if matches!(kind, CellKind::Bridge | CellKind::Ford) {
            continue;
        }
        let h = grid.height(x, z);
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            let nkind = road_cell_kind(occ, border_roads, nx, nz);
            if !nkind.is_road_surface() {
                continue;
            }
            if matches!(nkind, CellKind::Bridge | CellKind::Ford) {
                continue;
            }
            if (grid.height(nx, nz) - h).abs() <= 2 {
                continue;
            }
            drop.push((x, z));
            break;
        }
    }
    for (x, z) in drop {
        if is_gate_surface(road_cell_kind(occ, border_roads, x, z)) {
            continue;
        }
        occ.set(x, z, CellKind::Green, true);
        border_roads.remove(&(x, z));
    }
}

/// Roads painted onto water become bridges so the walk-test sees a standable surface.
fn seal_wet_roads(occ: &mut Occupancy, grid: &HeightGrid) {
    let bounds = occ.bounds;
    let mut updates = Vec::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            let kind = occ.kind(x, z);
            if !matches!(
                kind,
                CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
            ) {
                continue;
            }
            if grid.is_dry(x, z) {
                continue;
            }
            updates.push((x, z));
        }
    }
    for (x, z) in updates {
        occ.set(x, z, CellKind::Bridge, true);
    }
}

fn thicken_thin_roads(occ: &mut Occupancy, grid: &HeightGrid) {
    let bounds = occ.bounds;
    let mut add = Vec::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if !matches!(
                occ.kind(x, z),
                CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
            ) {
                continue;
            }
            for (px, pz) in [(1, 0), (0, 1)] {
                for o in [-1, 1] {
                    let rx = x + px * o;
                    let rz = z + pz * o;
                    if occ.kind(rx, rz).is_road_surface() {
                        continue;
                    }
                    if occ.kind(rx, rz).is_castle() || occ.kind(rx, rz).is_wall_ribbon() {
                        continue;
                    }
                    if !matches!(
                        occ.kind(rx, rz),
                        CellKind::Empty
                            | CellKind::Green
                            | CellKind::Farm
                            | CellKind::FarmEdge
                            | CellKind::Eave
                            | CellKind::Hedge
                    ) {
                        continue;
                    }
                    if !grid.is_dry(rx, rz) {
                        continue;
                    }
                    if (grid.height(rx, rz) - grid.height(x, z)).abs() > 2 {
                        continue;
                    }
                    add.push((rx, rz));
                }
            }
        }
    }
    for (x, z) in add {
        if matches!(
            occ.kind(x, z),
            CellKind::Empty
                | CellKind::Green
                | CellKind::Farm
                | CellKind::FarmEdge
                | CellKind::Eave
                | CellKind::Hedge
        ) {
            occ.set(x, z, CellKind::Road, true);
        }
    }
}

fn paint_winding_lanes(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    inner: Rect,
    outer: Rect,
    castle: Rect,
    rng: &mut TownRng,
    roads: &mut Vec<RoadInfo>,
) {
    let mut unused = HashMap::new();
    let mut pts = Vec::new();
    let keep = castle.inflate(6);
    for _ in 0..14 {
        let x = rng.gen_range(outer.min_x + 6, outer.max_x - 5);
        let z = rng.gen_range(outer.min_z + 6, outer.max_z - 5);
        if keep.contains(x, z) || inner.deflate(8).contains(x, z) {
            continue;
        }
        if occ.kind(x, z).is_castle() {
            continue;
        }
        if !grid.is_dry(x, z) {
            continue;
        }
        pts.push((x, z));
    }
    for pair in pts.windows(2) {
        let path = astar(grid, outer, pair[0], pair[1])
            .unwrap_or_else(|| bresenham(pair[0].0, pair[0].1, pair[1].0, pair[1].1));
        let path: Vec<_> = path
            .into_iter()
            .filter(|&(x, z)| {
                outer.contains(x, z)
                    && grid.is_dry(x, z)
                    && !occ.kind(x, z).is_castle()
                    && !matches!(
                        occ.kind(x, z),
                        CellKind::Harbor
                            | CellKind::Ship
                            | CellKind::Boat
                            | CellKind::Dock
                            | CellKind::Quay
                            | CellKind::Breakwater
                    )
            })
            .collect();
        if path.len() < 2 {
            continue;
        }
        if let (Some(&first), Some(&last)) = (path.first(), path.last()) {
            paint_path(occ, &mut unused, grid, &path);
            roads.push(RoadInfo {
                from: [first.0, first.1],
                to: [last.0, last.1],
                points: path.iter().map(|&(x, z)| [x, z]).collect(),
            });
        }
    }
}

fn terrain_allows_road(grid: &HeightGrid, x: i32, z: i32) -> bool {
    // Shallow fords and wet banks, not open sea. Depth 3+ is a harbour berth
    // or a river channel; paving those is how outbound legs used to paint
    // unwalkable Bridge ribbons that led nowhere.
    grid.is_dry(x, z) || grid.water_depth(x, z) <= 2
}

fn stamp_country_road_cell(
    occ: &mut Occupancy,
    overlay: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
    x: i32,
    z: i32,
    kind: CellKind,
) {
    if !terrain_allows_road(grid, x, z) {
        return;
    }
    let kind = if !grid.is_dry(x, z)
        && matches!(
            kind,
            CellKind::Road
                | CellKind::RoadStairN
                | CellKind::RoadStairS
                | CellKind::RoadStairE
                | CellKind::RoadStairW
        ) {
        CellKind::Bridge
    } else {
        kind
    };
    if occ.bounds.contains(x, z) {
        let cell = occ.kind(x, z);
        // Country tracks must not nibble ships, walls or lots. Chapel
        // roads used to wipe the harbour cog by overwriting Ship cells.
        if !road_may_overwrite(cell) {
            return;
        }
        occ.set(
            x,
            z,
            kind,
            matches!(
                cell,
                CellKind::Empty
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Plaza
                    | CellKind::Green
            ),
        );
    } else {
        overlay.entry((x, z)).or_insert(kind);
    }
}

fn stamp_road_cell(
    occ: &mut Occupancy,
    overlay: &mut HashMap<(i32, i32), CellKind>,
    grid: &HeightGrid,
    x: i32,
    z: i32,
    kind: CellKind,
) {
    let kind = if !grid.is_dry(x, z)
        && matches!(
            kind,
            CellKind::Road
                | CellKind::RoadStairN
                | CellKind::RoadStairS
                | CellKind::RoadStairE
                | CellKind::RoadStairW
        ) {
        CellKind::Bridge
    } else {
        kind
    };
    if occ.bounds.contains(x, z) {
        let cell = occ.kind(x, z);
        // Same allowlist as country tracks: POI and outbound roads must not
        // nibble ships, quays, mills or lots.
        if !road_may_overwrite(cell) {
            return;
        }
        occ.set(
            x,
            z,
            kind,
            matches!(
                cell,
                CellKind::Empty
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Market
                    | CellKind::Plaza
                    | CellKind::Green
            ),
        );
    } else {
        overlay.entry((x, z)).or_insert(kind);
    }
}

fn road_may_overwrite(cell: CellKind) -> bool {
    matches!(
        cell,
        CellKind::Empty
            | CellKind::Farm
            | CellKind::FarmEdge
            | CellKind::Plaza
            | CellKind::Market
            | CellKind::Green
            | CellKind::Hedge
            | CellKind::FieldWall
            | CellKind::Eave
            | CellKind::Orchard
            | CellKind::Pasture
            | CellKind::Road
            | CellKind::RoadStairN
            | CellKind::RoadStairS
            | CellKind::RoadStairE
            | CellKind::RoadStairW
            | CellKind::Bridge
    )
}

fn prune_dangling_roads(
    occ: &mut Occupancy,
    gates: &[GateInfo],
    scenes: &[Scene],
    roads: &mut Vec<RoadInfo>,
) {
    let bounds = occ.bounds;
    let mut seed = HashSet::new();
    for gate in gates {
        seed.insert((gate.x, gate.z));
        for dz in -2..=2 {
            for dx in -2..=2 {
                let x = gate.x + dx;
                let z = gate.z + dz;
                if occ.kind(x, z).is_walkable_road() {
                    seed.insert((x, z));
                }
            }
        }
    }
    for scene in scenes {
        if !poi_needs_road(scene.kind) {
            continue;
        }
        for z in scene.rect.min_z..=scene.rect.max_z {
            for x in scene.rect.min_x..=scene.rect.max_x {
                if occ.kind(x, z).is_walkable_road() {
                    seed.insert((x, z));
                }
            }
        }
    }
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if !occ.kind(x, z).is_walkable_road() {
                continue;
            }
            let edge =
                x == bounds.min_x || x == bounds.max_x || z == bounds.min_z || z == bounds.max_z;
            if edge
                || matches!(
                    occ.kind(x, z),
                    CellKind::TownGate
                        | CellKind::CastleGate
                        | CellKind::PalisadeGate
                        | CellKind::FortressGate
                        | CellKind::Plaza
                        | CellKind::Market
                        | CellKind::Bridge
                        | CellKind::Ford
                )
            {
                seed.insert((x, z));
            }
        }
    }
    let mut keep = HashSet::new();
    let mut stack: Vec<(i32, i32)> = seed.into_iter().collect();
    while let Some((x, z)) = stack.pop() {
        if !keep.insert((x, z)) {
            continue;
        }
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            if occ.kind(nx, nz).is_walkable_road() && !keep.contains(&(nx, nz)) {
                stack.push((nx, nz));
            }
        }
    }
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if occ.kind(x, z).is_walkable_road() && !keep.contains(&(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    roads.retain(|road| {
        road.points.iter().any(|p| keep.contains(&(p[0], p[1])))
            || road.points.len() >= 8
                && road
                    .points
                    .last()
                    .is_some_and(|p| !bounds.contains(p[0], p[1]))
    });
}

fn poi_needs_road(kind: SceneKind) -> bool {
    matches!(
        kind,
        SceneKind::RoadsideInn
            | SceneKind::TollBridge
            | SceneKind::RuinedAbbey
            | SceneKind::CastleRuin
            | SceneKind::RuinedCastle
            | SceneKind::PillagerStronghold
            | SceneKind::WalledMarket
            | SceneKind::MillHamlet
            | SceneKind::Beacon
            | SceneKind::Quarry
            | SceneKind::Monastery
            | SceneKind::HuntingLodge
            | SceneKind::Manor
            | SceneKind::RidgeMill
            | SceneKind::PilgrimChapel
            | SceneKind::Hamlet
            | SceneKind::CathedralCity
            | SceneKind::MountainFortress
            | SceneKind::BanditWarCamp
    )
}

fn prune_stray_field_walls(occ: &mut Occupancy) {
    let bounds = occ.bounds;
    let mut seen = HashSet::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if occ.kind(x, z) != CellKind::FieldWall || !seen.insert((x, z)) {
                continue;
            }
            let mut cells = vec![(x, z)];
            let mut i = 0;
            while i < cells.len() {
                let (cx, cz) = cells[i];
                i += 1;
                for dir in Dir::ALL {
                    let nx = cx + dir.dx();
                    let nz = cz + dir.dz();
                    if occ.kind(nx, nz) == CellKind::FieldWall && seen.insert((nx, nz)) {
                        cells.push((nx, nz));
                    }
                }
            }
            let wallish = |kind: CellKind| {
                matches!(
                    kind,
                    CellKind::FieldWall
                        | CellKind::Lychgate
                        | CellKind::Palisade
                        | CellKind::PalisadeGate
                )
            };
            let closed_or_farm = cells.iter().all(|&(cx, cz)| {
                let n = Dir::ALL
                    .iter()
                    .filter(|dir| wallish(occ.kind(cx + dir.dx(), cz + dir.dz())))
                    .count();
                n >= 2
            }) || cells.iter().any(|&(cx, cz)| {
                Dir::ALL.iter().any(|dir| {
                    matches!(
                        occ.kind(cx + dir.dx(), cz + dir.dz()),
                        CellKind::Farm
                            | CellKind::FarmEdge
                            | CellKind::Pasture
                            | CellKind::Orchard
                            | CellKind::Grave
                            | CellKind::Lychgate
                    )
                })
            });
            if closed_or_farm {
                continue;
            }
            for (cx, cz) in cells {
                occ.set(cx, cz, CellKind::Empty, true);
            }
        }
    }
}

fn thicken_water_bridges(occ: &mut Occupancy, grid: &HeightGrid) {
    let bounds = occ.bounds;
    let mut seen = HashSet::new();
    let mut blobs = Vec::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if occ.kind(x, z) != CellKind::Bridge || !seen.insert((x, z)) {
                continue;
            }
            let mut cells = vec![(x, z)];
            let mut i = 0;
            while i < cells.len() {
                let (cx, cz) = cells[i];
                i += 1;
                for dir in Dir::ALL {
                    let nx = cx + dir.dx();
                    let nz = cz + dir.dz();
                    if occ.kind(nx, nz) == CellKind::Bridge && seen.insert((nx, nz)) {
                        cells.push((nx, nz));
                    }
                }
            }
            blobs.push(cells);
        }
    }
    for cells in blobs {
        let min_x = cells.iter().map(|c| c.0).min().unwrap_or(0);
        let max_x = cells.iter().map(|c| c.0).max().unwrap_or(0);
        let min_z = cells.iter().map(|c| c.1).min().unwrap_or(0);
        let max_z = cells.iter().map(|c| c.1).max().unwrap_or(0);
        let along_x = max_x - min_x >= max_z - min_z;
        let length = if along_x {
            max_x - min_x + 1
        } else {
            max_z - min_z + 1
        };
        if length < 6 {
            continue;
        }
        let half = if length >= 36 { 2 } else { 1 };
        for &(bx, bz) in &cells {
            for d in -half..=half {
                let (nx, nz) = if along_x { (bx, bz + d) } else { (bx + d, bz) };
                if !occ.bounds.contains(nx, nz) {
                    continue;
                }
                let kind = occ.kind(nx, nz);
                if kind.is_castle() {
                    continue;
                }
                let wet = !grid.is_dry(nx, nz)
                    || matches!(kind, CellKind::Harbor | CellKind::Dock | CellKind::Bridge);
                if wet
                    && matches!(
                        kind,
                        CellKind::Empty
                            | CellKind::Green
                            | CellKind::Farm
                            | CellKind::FarmEdge
                            | CellKind::Harbor
                            | CellKind::Dock
                            | CellKind::Bridge
                            | CellKind::Hedge
                            | CellKind::Orchard
                            | CellKind::Pasture
                    )
                {
                    occ.set(nx, nz, CellKind::Bridge, true);
                }
            }
        }
        let dir = if along_x { Dir::East } else { Dir::South };
        for &(ex, ez, out) in &[(min_x, min_z, dir.opposite()), (max_x, max_z, dir)] {
            for step in 1..=4 {
                let nx = ex + out.dx() * step;
                let nz = ez + out.dz() * step;
                if !occ.bounds.contains(nx, nz) || !grid.is_dry(nx, nz) {
                    break;
                }
                for d in -1..=1 {
                    let (cx, cz) = if along_x { (nx, nz + d) } else { (nx + d, nz) };
                    if !occ.bounds.contains(cx, cz) {
                        continue;
                    }
                    if matches!(
                        occ.kind(cx, cz),
                        CellKind::Empty
                            | CellKind::Green
                            | CellKind::Farm
                            | CellKind::FarmEdge
                            | CellKind::Hedge
                    ) {
                        occ.set(cx, cz, CellKind::Road, true);
                    }
                }
            }
        }
        if length >= 28 {
            let mx = (min_x + max_x) / 2;
            let mz = (min_z + max_z) / 2;
            let pad = Rect::new(mx - 1, mz - 1, mx + 1, mz + 1);
            let mut free = true;
            for z in pad.min_z..=pad.max_z {
                for x in pad.min_x..=pad.max_x {
                    if occ.kind(x, z).is_castle()
                        || matches!(
                            occ.kind(x, z),
                            CellKind::Building | CellKind::TownWall | CellKind::TownGate
                        )
                    {
                        free = false;
                    }
                }
            }
            if free && occ.bounds.contains(pad.min_x, pad.min_z) {
                occ.fill(pad, CellKind::TownTower, true);
            }
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct Node {
    f: i32,
    x: i32,
    z: i32,
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .cmp(&self.f)
            .then_with(|| self.x.cmp(&other.x))
            .then_with(|| self.z.cmp(&other.z))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn road_blocked(occ: &Occupancy, x: i32, z: i32) -> bool {
    let kind = occ.kind(x, z);
    if kind.is_walkable_road() {
        return false;
    }
    kind.is_castle()
        || kind.is_wall_ribbon()
        || matches!(
            kind,
            CellKind::Building
                | CellKind::TownTower
                | CellKind::PalisadeGate
                | CellKind::Ruin
                | CellKind::Ship
                | CellKind::Harbor
                | CellKind::Dock
                | CellKind::Quay
                | CellKind::Breakwater
                | CellKind::Boat
                | CellKind::Crane
                | CellKind::Lighthouse
                | CellKind::Well
        )
}

fn walk_astar(
    occ: Option<&Occupancy>,
    grid: &HeightGrid,
    bounds: Rect,
    start: (i32, i32),
    goal: (i32, i32),
) -> Option<Vec<(i32, i32)>> {
    walk_astar_budget(occ, grid, bounds, start, goal, 24_000)
}

fn walk_astar_budget(
    occ: Option<&Occupancy>,
    grid: &HeightGrid,
    bounds: Rect,
    start: (i32, i32),
    goal: (i32, i32),
    max_nodes: u32,
) -> Option<Vec<(i32, i32)>> {
    walk_astar_budget_dh(occ, grid, bounds, start, goal, max_nodes, 2, &[])
}

fn walk_astar_budget_dh(
    occ: Option<&Occupancy>,
    grid: &HeightGrid,
    bounds: Rect,
    start: (i32, i32),
    goal: (i32, i32),
    max_nodes: u32,
    max_dh: i32,
    avoid: &[Rect],
) -> Option<Vec<(i32, i32)>> {
    let mut open = BinaryHeap::new();
    let mut came: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    let mut gscore: HashMap<(i32, i32), i32> = HashMap::new();
    open.push(Node {
        f: heur(start, goal),
        x: start.0,
        z: start.1,
    });
    gscore.insert(start, 0);
    let mut guard = 0u32;
    while let Some(Node { x, z, .. }) = open.pop() {
        guard += 1;
        if guard > max_nodes {
            break;
        }
        if (x, z) == goal {
            return Some(rebuild_walk(&came, start, goal));
        }
        let g = *gscore.get(&(x, z)).unwrap_or(&i32::MAX);
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            if !bounds.inflate(8).contains(nx, nz) {
                continue;
            }
            if occ.is_some_and(|occ| road_blocked(occ, nx, nz)) {
                continue;
            }
            if !terrain_allows_road(grid, nx, nz) {
                continue;
            }
            let dh = (grid.height(nx, nz) - grid.height(x, z)).abs();
            if dh > max_dh {
                continue;
            }
            let mut cost = 1 + dh;
            if grid.height(nx, nz) <= grid.sea_level + 1 {
                cost += 20;
            }
            if avoid.iter().any(|rect| rect.contains(nx, nz)) {
                cost += 80;
            }
            let tentative = g.saturating_add(cost);
            if tentative < *gscore.get(&(nx, nz)).unwrap_or(&i32::MAX) {
                came.insert((nx, nz), (x, z));
                gscore.insert((nx, nz), tentative);
                open.push(Node {
                    f: tentative + heur((nx, nz), goal),
                    x: nx,
                    z: nz,
                });
            }
        }
    }
    let (&(bx, bz), _) = gscore.iter().min_by_key(|entry| {
        let &(x, z) = entry.0;
        (heur((x, z), goal), heur((x, z), start))
    })?;
    if (bx, bz) == start || heur((bx, bz), goal) > 16 {
        return None;
    }
    Some(rebuild_walk(&came, start, (bx, bz)))
}

fn rebuild_walk(
    came: &HashMap<(i32, i32), (i32, i32)>,
    start: (i32, i32),
    goal: (i32, i32),
) -> Vec<(i32, i32)> {
    let mut cur = goal;
    let mut points = vec![cur];
    let mut guard = 0u32;
    while cur != start && guard < 200_000 {
        guard += 1;
        let Some(&prev) = came.get(&cur) else {
            break;
        };
        cur = prev;
        points.push(cur);
    }
    points.reverse();
    points
}

fn astar(
    grid: &HeightGrid,
    bounds: Rect,
    start: (i32, i32),
    goal: (i32, i32),
) -> Option<Vec<(i32, i32)>> {
    let step = 4;
    let snap = |v: i32| v / step * step;
    let start = (snap(start.0), snap(start.1));
    let goal = (snap(goal.0), snap(goal.1));
    let mut open = BinaryHeap::new();
    let mut came: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    let mut gscore: HashMap<(i32, i32), i32> = HashMap::new();
    open.push(Node {
        f: heur(start, goal),
        x: start.0,
        z: start.1,
    });
    gscore.insert(start, 0);
    let mut guard = 0u32;
    while let Some(Node { x, z, .. }) = open.pop() {
        guard += 1;
        if guard > 24_000 {
            break;
        }
        if (x, z) == goal {
            return Some(rebuild(&came, start, goal));
        }
        let g = *gscore.get(&(x, z)).unwrap_or(&i32::MAX);
        for dir in Dir::ALL {
            let nx = x + dir.dx() * step;
            let nz = z + dir.dz() * step;
            if !bounds.inflate(8).contains(nx, nz) {
                continue;
            }
            let dh = (grid.height(nx, nz) - grid.height(x, z)).abs();
            let slope = dh * 100 / step;
            // 1:4 is 25. Penalize steeper; allow stairs.
            let mut cost = step + slope.max(0);
            if slope > 25 {
                cost += (slope - 25) * 4;
            }
            if slope > 50 {
                cost += 40;
            }
            if grid.height(nx, nz) <= grid.sea_level + 1 {
                cost += 360;
            }
            let tentative = g.saturating_add(cost);
            if tentative < *gscore.get(&(nx, nz)).unwrap_or(&i32::MAX) {
                came.insert((nx, nz), (x, z));
                gscore.insert((nx, nz), tentative);
                open.push(Node {
                    f: tentative + heur((nx, nz), goal),
                    x: nx,
                    z: nz,
                });
            }
        }
    }
    None
}

fn heur(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

fn rebuild(
    came: &HashMap<(i32, i32), (i32, i32)>,
    start: (i32, i32),
    goal: (i32, i32),
) -> Vec<(i32, i32)> {
    let mut cur = goal;
    let mut points = vec![cur];
    while cur != start {
        if let Some(&prev) = came.get(&cur) {
            let line = bresenham(prev.0, prev.1, cur.0, cur.1);
            points.extend(line.into_iter().rev().skip(1));
            cur = prev;
        } else {
            break;
        }
    }
    points.reverse();
    points
}

fn place_lots(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    market: Rect,
    rng: &mut TownRng,
    seed: u64,
    palette: PaletteKind,
    capital: bool,
) -> Vec<Lot> {
    let mut lots = Vec::new();
    let cap = if palette.is_stilt() {
        160
    } else if capital {
        110
    } else {
        90
    };
    place_lots_in(occ, grid, town, market, rng, seed, palette, &mut lots, cap);
    lots
}

fn place_lots_in(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    market: Rect,
    rng: &mut TownRng,
    seed: u64,
    palette: PaletteKind,
    lots: &mut Vec<Lot>,
    cap: usize,
) {
    let kinds = lot_kinds(palette);
    let steep = grid.rect_relief(town) > 10;
    let (z_step, x_step) = if palette.is_stilt() || steep {
        (6, 5)
    } else {
        (8, 7)
    };
    for z in (town.min_z + 5..town.max_z - 5).step_by(z_step) {
        for x in (town.min_x + 5..town.max_x - 5).step_by(x_step) {
            let jx = x + rng.gen_range(-2, 3);
            let jz = z + rng.gen_range(-2, 3);
            if market.inflate(3).contains(jx, jz) {
                continue;
            }
            let Some(&kind) = rng.choose(kinds) else {
                continue;
            };
            let (mut w, mut d) = kind.size();
            w += rng.gen_range(0, 2);
            d += rng.gen_range(0, 2);
            if rng.chance(1, 3) {
                std::mem::swap(&mut w, &mut d);
            }
            let rect = Rect::new(jx, jz, jx + w - 1, jz + d - 1);
            if !town.contains(rect.max_x, rect.max_z) {
                continue;
            }
            if palette.is_stilt() && !grid.rect_is_stiltable(rect) && !grid.rect_is_buildable(rect)
            {
                continue;
            }
            if rect_hits_keep_court(occ, rect) {
                continue;
            }
            if rect_hits_mill_sail(lots, rect) {
                continue;
            }
            let facing = facing_toward_road(occ, rect)
                .unwrap_or(*rng.choose(&Dir::ALL).unwrap_or(&Dir::South));
            if try_lot_spaced(occ, grid, lots, seed, kind, rect, facing).is_some() {
                if lots.len() >= cap {
                    return;
                }
                continue;
            }
            if palette.is_stilt() {
                continue;
            }
            let (cw, cd) = BuildingKind::Cottage.size();
            let cottage = Rect::new(jx, jz, jx + cw - 1, jz + cd - 1);
            if try_lot_spaced(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Cottage,
                cottage,
                facing,
            )
            .is_some()
                && lots.len() >= cap
            {
                return;
            }
        }
    }
    pack_hillside_infill(occ, grid, town, market, lots, seed, cap);
}

fn pack_hillside_infill(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    market: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    cap: usize,
) {
    if lots.len() >= cap {
        return;
    }
    let (cw, cd) = BuildingKind::Cottage.size();
    let mut z = town.min_z + 4;
    while z + cd <= town.max_z && lots.len() < cap {
        let mut x = town.min_x + 4;
        while x + cw <= town.max_x && lots.len() < cap {
            let cottage = Rect::new(x, z, x + cw - 1, z + cd - 1);
            let pad = Rect::new(x, z, x + 4, z + 4);
            if market.inflate(3).intersects(pad) || rect_hits_keep_court(occ, pad) {
                x += 2;
                continue;
            }
            if try_lot_spaced(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Cottage,
                cottage,
                Dir::South,
            )
            .is_some()
            {
                x += cw + Occupancy::LOT_CLEARANCE;
                continue;
            }
            if try_lot_spaced(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Cottage,
                pad,
                Dir::South,
            )
            .is_some()
            {
                x += 5 + Occupancy::LOT_CLEARANCE;
                continue;
            }
            x += 2;
        }
        z += 2;
    }
}

fn paint_street_infill(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    market: Rect,
    palette: PaletteKind,
    rng: &mut TownRng,
    capital: bool,
) {
    let kinds: &[BuildingKind] = match palette {
        PaletteKind::Sandstone => &[
            BuildingKind::Cottage,
            BuildingKind::Townhouse,
            BuildingKind::Townhouse,
            BuildingKind::Blacksmith,
            BuildingKind::Tavern,
            BuildingKind::Cottage,
        ],
        PaletteKind::Spruce => &[
            BuildingKind::Cottage,
            BuildingKind::Longhouse,
            BuildingKind::Timber,
            BuildingKind::Blacksmith,
            BuildingKind::Tavern,
            BuildingKind::Cottage,
        ],
        PaletteKind::Oak => &[
            BuildingKind::Cottage,
            BuildingKind::Timber,
            BuildingKind::Townhouse,
            BuildingKind::Blacksmith,
            BuildingKind::Tavern,
            BuildingKind::Cottage,
        ],
        PaletteKind::Mangrove => &[
            BuildingKind::StiltHouse,
            BuildingKind::StiltHouse,
            BuildingKind::FishMarket,
            BuildingKind::Blacksmith,
            BuildingKind::Tavern,
            BuildingKind::Cottage,
        ],
    };
    let cap = if capital { 44 } else { 28 };
    let mut extra = 0;
    let mut z = town.min_z + 4;
    while z <= town.max_z - 4 && extra < cap {
        let mut x = town.min_x + 4;
        while x <= town.max_x - 4 && extra < cap {
            if !matches!(
                occ.kind(x, z),
                CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
            ) {
                x += 5;
                continue;
            }
            let Some(&kind) = rng.choose(kinds) else {
                x += 5;
                continue;
            };
            let (w, d) = kind.size();
            for dir in Dir::ALL {
                let ox = x + dir.dx() * (w / 2 + 3);
                let oz = z + dir.dz() * (d / 2 + 3);
                let rect = Rect::new(
                    ox - w / 2,
                    oz - d / 2,
                    ox - w / 2 + w - 1,
                    oz - d / 2 + d - 1,
                );
                if market.inflate(3).intersects(rect)
                    || !town.contains(rect.min_x, rect.min_z)
                    || !town.contains(rect.max_x, rect.max_z)
                {
                    continue;
                }
                if try_lot_spaced(occ, grid, lots, seed, kind, rect, dir.opposite()).is_some() {
                    extra += 1;
                    break;
                }
            }
            x += 6;
        }
        z += 6;
    }
}

fn lot_kinds(palette: PaletteKind) -> &'static [BuildingKind] {
    match palette {
        PaletteKind::Oak => &[
            BuildingKind::Church,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
            BuildingKind::Townhouse,
            BuildingKind::Timber,
            BuildingKind::Timber,
            BuildingKind::Townhouse,
            BuildingKind::Longhouse,
            BuildingKind::Cottage,
            BuildingKind::Cottage,
            BuildingKind::Townhouse,
            BuildingKind::Barn,
            BuildingKind::Stall,
            BuildingKind::Stall,
            BuildingKind::Stall,
        ],
        PaletteKind::Spruce => &[
            BuildingKind::Church,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
            BuildingKind::Cottage,
            BuildingKind::Cottage,
            BuildingKind::Timber,
            BuildingKind::Townhouse,
            BuildingKind::Cottage,
            BuildingKind::Cottage,
            BuildingKind::Smokehouse,
            BuildingKind::Timber,
            BuildingKind::Barn,
            BuildingKind::Stall,
            BuildingKind::Stall,
            BuildingKind::Stall,
        ],
        PaletteKind::Sandstone => &[
            BuildingKind::Church,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
            BuildingKind::Townhouse,
            BuildingKind::Townhouse,
            BuildingKind::Bazaar,
            BuildingKind::Cottage,
            BuildingKind::Cottage,
            BuildingKind::Cottage,
            BuildingKind::Townhouse,
            BuildingKind::Barn,
            BuildingKind::Stall,
            BuildingKind::Stall,
            BuildingKind::Stall,
        ],
        PaletteKind::Mangrove => &[
            BuildingKind::Chapel,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
            BuildingKind::StiltHouse,
            BuildingKind::StiltHouse,
            BuildingKind::FishMarket,
            BuildingKind::Cottage,
            BuildingKind::StiltHouse,
            BuildingKind::Cottage,
            BuildingKind::FishMarket,
            BuildingKind::TownHall,
            BuildingKind::Barn,
            BuildingKind::Stall,
            BuildingKind::Stall,
        ],
    }
}

fn convert_stilt_palisade(occ: &mut Occupancy, town: Rect) {
    let search = town.inflate(2);
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            match occ.kind(x, z) {
                CellKind::TownWall | CellKind::TownTower => {
                    if (x + z) % 3 == 0 {
                        occ.set(x, z, CellKind::Palisade, true);
                    } else {
                        occ.set(x, z, CellKind::Empty, true);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Palisade on wet ground too: `paint_town_wall` skips water, which left
/// swamp towns with no ring at all.
fn paint_stilt_palisade_ring(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    castle: Rect,
    gate: Dir,
) {
    let wall = town.inflate(2);
    let verts = [
        (wall.min_x, wall.min_z),
        (wall.max_x, wall.min_z),
        (wall.max_x, wall.max_z),
        (wall.min_x, wall.max_z),
    ];
    for i in 0..4 {
        let a = verts[i];
        let b = verts[(i + 1) % 4];
        let skip = match gate {
            Dir::South => a.1 == wall.min_z && b.1 == wall.min_z,
            Dir::North => a.1 == wall.max_z && b.1 == wall.max_z,
            Dir::East => a.0 == wall.min_x && b.0 == wall.min_x,
            Dir::West => a.0 == wall.max_x && b.0 == wall.max_x,
        };
        if skip {
            continue;
        }
        for (x, z) in bresenham(a.0, a.1, b.0, b.1) {
            if castle.contains(x, z) {
                continue;
            }
            if grid.water_depth(x, z) > 8 {
                continue;
            }
            let kind = occ.kind(x, z);
            if (x + z) % 3 != 0 {
                continue;
            }
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownGate
                        | CellKind::PalisadeGate
                        | CellKind::Road
                        | CellKind::RoadStairN
                        | CellKind::RoadStairS
                        | CellKind::RoadStairE
                        | CellKind::RoadStairW
                        | CellKind::Bridge
                        | CellKind::Boardwalk
                )
            {
                continue;
            }
            occ.set(x, z, CellKind::Palisade, true);
        }
    }
}

fn boardwalk_plankable(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Harbor
            | CellKind::Dock
            | CellKind::Eave
            | CellKind::Plaza
            | CellKind::Hedge
            | CellKind::HerbGarden
            | CellKind::Boardwalk
    )
}

fn paint_boardwalk_run(occ: &mut Occupancy, x: i32, z: i32, along: Dir) {
    let side = match along {
        Dir::North | Dir::South => Dir::East,
        Dir::East | Dir::West => Dir::South,
    };
    // Four cells across: centre, one to port, two to starboard.
    for o in -1..=2 {
        let nx = x + side.dx() * o;
        let nz = z + side.dz() * o;
        if o == 0 || boardwalk_plankable(occ.kind(nx, nz)) {
            occ.set(nx, nz, CellKind::Boardwalk, true);
        }
    }
}

fn connect_lot_boardwalk(occ: &mut Occupancy, lot: &Lot) {
    let (dx, dz) = (lot.facing.dx(), lot.facing.dz());
    let (sx, sz) = match lot.facing {
        Dir::North => (lot.rect.center().0, lot.rect.min_z),
        Dir::South => (lot.rect.center().0, lot.rect.max_z),
        Dir::West => (lot.rect.min_x, lot.rect.center().1),
        Dir::East => (lot.rect.max_x, lot.rect.center().1),
    };
    let start = (sx + dx, sz + dz);
    let start_kind = occ.kind(start.0, start.1);
    if start_kind.is_road_surface() && start_kind != CellKind::Boardwalk {
        return;
    }
    if start_kind == CellKind::Boardwalk && boardwalk_reaches_land(occ, start) {
        return;
    }
    let mut q = VecDeque::from([start]);
    let mut prev: HashMap<(i32, i32), (i32, i32)> = HashMap::new();
    prev.insert(start, start);
    let mut found = None;
    while let Some((x, z)) = q.pop_front() {
        if prev.len() > 2400 {
            break;
        }
        let kind = occ.kind(x, z);
        if kind.is_road_surface() {
            found = Some((x, z));
            break;
        }
        if !boardwalk_plankable(kind) && (x, z) != start {
            continue;
        }
        for dir in Dir::ALL {
            let n = (x + dir.dx(), z + dir.dz());
            if prev.contains_key(&n) || !occ.bounds.contains(n.0, n.1) {
                continue;
            }
            let nk = occ.kind(n.0, n.1);
            if nk.is_road_surface() {
                prev.insert(n, (x, z));
                found = Some(n);
                break;
            }
            if boardwalk_plankable(nk) {
                prev.insert(n, (x, z));
                q.push_back(n);
            }
        }
        if found.is_some() {
            break;
        }
    }
    let Some(mut cur) = found else {
        return;
    };
    for _ in 0..512 {
        if cur == start {
            break;
        }
        let (x, z) = cur;
        if !occ.kind(x, z).is_road_surface() || occ.kind(x, z) == CellKind::Boardwalk {
            let along = Dir::ALL
                .into_iter()
                .find(|dir| prev.get(&cur) == Some(&(x - dir.dx(), z - dir.dz())))
                .unwrap_or(lot.facing);
            paint_boardwalk_run(occ, x, z, along);
        }
        let Some(&p) = prev.get(&cur) else {
            break;
        };
        if p == cur {
            break;
        }
        cur = p;
    }
    if boardwalk_plankable(occ.kind(start.0, start.1)) {
        paint_boardwalk_run(occ, start.0, start.1, lot.facing);
    }
}

fn paint_boardwalks(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &[Lot],
    town: Rect,
    palette: PaletteKind,
) {
    if !palette.is_stilt() {
        return;
    }
    let mut marsh_lots: Vec<&Lot> = lots
        .iter()
        .filter(|lot| town.inflate(12).intersects(lot.rect))
        .collect();
    marsh_lots.sort_by_key(|lot| {
        let (cx, cz) = lot.rect.center();
        nearest_land_road(occ, cx, cz)
    });
    for lot in marsh_lots {
        connect_lot_boardwalk(occ, lot);
    }
    widen_town_streets(occ, grid, town, true);
    prune_dangling_boardwalks(occ, lots, town);
}

/// Grow in-town road and boardwalk runs to at least four cells across.
fn widen_town_streets(occ: &mut Occupancy, grid: &HeightGrid, town: Rect, stilt: bool) {
    let mut cells = Vec::new();
    for z in town.min_z..=town.max_z {
        for x in town.min_x..=town.max_x {
            if occ.kind(x, z).is_road_surface() {
                cells.push((x, z));
            }
        }
    }
    for (x, z) in cells {
        let horiz = street_run(occ, x, z, 1, 0);
        let vert = street_run(occ, x, z, 0, 1);
        if horiz.min(vert) >= 4 {
            continue;
        }
        let (dx, dz) = if horiz <= vert { (1, 0) } else { (0, 1) };
        for sign in [1, -1] {
            let mut t = 1;
            while t <= 2 {
                let nx = x + dx * sign * t;
                let nz = z + dz * sign * t;
                if occ.kind(nx, nz).is_road_surface() {
                    t += 1;
                    continue;
                }
                if occ.kind(nx, nz).is_castle()
                    || occ.kind(nx, nz).is_wall_ribbon()
                    || occ.kind(nx, nz) == CellKind::Building
                {
                    break;
                }
                if (grid.height(nx, nz) - grid.height(x, z)).abs() > 2 {
                    break;
                }
                if stilt && boardwalk_plankable(occ.kind(nx, nz)) {
                    occ.set(nx, nz, CellKind::Boardwalk, true);
                } else if matches!(
                    occ.kind(nx, nz),
                    CellKind::Empty
                        | CellKind::Green
                        | CellKind::Plaza
                        | CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Hedge
                        | CellKind::Eave
                ) {
                    occ.set(nx, nz, CellKind::Road, true);
                }
                break;
            }
        }
    }
}

fn street_run(occ: &Occupancy, x: i32, z: i32, dx: i32, dz: i32) -> i32 {
    let mut n = 1;
    let mut t = 1;
    while occ.kind(x + dx * t, z + dz * t).is_road_surface() && t < 48 {
        n += 1;
        t += 1;
    }
    t = 1;
    while occ.kind(x - dx * t, z - dz * t).is_road_surface() && t < 48 {
        n += 1;
        t += 1;
    }
    n
}

fn nearest_land_road(occ: &Occupancy, x: i32, z: i32) -> i32 {
    let mut best = i32::MAX;
    for dz in -48..=48 {
        for dx in -48..=48 {
            let kind = occ.kind(x + dx, z + dz);
            if kind.is_road_surface() && kind != CellKind::Boardwalk {
                best = best.min(dx.abs().max(dz.abs()));
            }
        }
    }
    best
}

fn boardwalk_reaches_land(occ: &Occupancy, start: (i32, i32)) -> bool {
    let mut seen = HashSet::new();
    let mut q = VecDeque::from([start]);
    seen.insert(start);
    while let Some((x, z)) = q.pop_front() {
        if seen.len() > 800 {
            break;
        }
        let kind = occ.kind(x, z);
        if kind.is_road_surface() && kind != CellKind::Boardwalk {
            return true;
        }
        if kind != CellKind::Boardwalk && (x, z) != start {
            continue;
        }
        for dir in Dir::ALL {
            let n = (x + dir.dx(), z + dir.dz());
            if seen.insert(n) {
                q.push_back(n);
            }
        }
    }
    false
}

fn prune_dangling_boardwalks(occ: &mut Occupancy, lots: &[Lot], town: Rect) {
    let search = town.inflate(16);
    let mut reached = HashSet::new();
    let mut q = VecDeque::new();
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            let kind = occ.kind(x, z);
            if kind.is_road_surface() && kind != CellKind::Boardwalk {
                q.push_back((x, z));
                reached.insert((x, z));
            }
        }
    }
    while let Some((x, z)) = q.pop_front() {
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            if occ.kind(nx, nz) != CellKind::Boardwalk {
                continue;
            }
            if reached.insert((nx, nz)) {
                q.push_back((nx, nz));
            }
        }
    }
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if occ.kind(x, z) == CellKind::Boardwalk && !reached.contains(&(x, z)) {
                occ.set(x, z, CellKind::Empty, true);
            }
        }
    }
    let mut passes = 0;
    loop {
        passes += 1;
        if passes > 64 {
            break;
        }
        let mut stripped = 0;
        for z in search.min_z..=search.max_z {
            for x in search.min_x..=search.max_x {
                if occ.kind(x, z) != CellKind::Boardwalk {
                    continue;
                }
                let at_door = lots.iter().any(|lot| {
                    Dir::ALL.iter().any(|dir| {
                        lot.rect.contains(x + dir.dx(), z + dir.dz())
                            && occ.kind(x + dir.dx(), z + dir.dz()) == CellKind::Building
                    })
                });
                if at_door {
                    continue;
                }
                let n = Dir::ALL
                    .iter()
                    .filter(|dir| occ.kind(x + dir.dx(), z + dir.dz()).is_road_surface())
                    .count();
                if n <= 1 {
                    occ.set(x, z, CellKind::Empty, true);
                    stripped += 1;
                }
            }
        }
        if stripped == 0 {
            break;
        }
    }
}

fn paint_eaves(occ: &mut Occupancy, rect: Rect) {
    for z in rect.min_z - 1..=rect.max_z + 1 {
        for x in rect.min_x - 1..=rect.max_x + 1 {
            if rect.contains(x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Empty | CellKind::Plaza | CellKind::Green
            ) {
                occ.set(x, z, CellKind::Eave, true);
            }
        }
    }
}

fn paint_swamp_bailey(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: &crate::castle::CastlePlan,
    lots: &mut Vec<Lot>,
    seed: u64,
    _palette: PaletteKind,
    rng: &mut TownRng,
) {
    let bailey = castle.bounds.deflate(8);
    for z in bailey.min_z..=bailey.max_z {
        for x in bailey.min_x..=bailey.max_x {
            let cell = occ.kind(x, z);
            if !matches!(
                cell,
                CellKind::CastleCourt | CellKind::Empty | CellKind::Green
            ) {
                continue;
            }
            if castle.keep.contains(x, z) || castle.hall.contains(x, z) {
                continue;
            }
            if castle.chapel.contains(x, z)
                || castle.kitchen.contains(x, z)
                || castle.stables.contains(x, z)
                || castle.barracks.contains(x, z)
            {
                continue;
            }
            if occ.kind(x, z).is_castle() && cell != CellKind::CastleCourt {
                continue;
            }
            let mix = (x.wrapping_mul(3) + z.wrapping_mul(7)).rem_euclid(8);
            let kind = match mix {
                0 => CellKind::Hedge,
                1 | 2 => CellKind::HerbGarden,
                3 => CellKind::Plaza,
                _ => CellKind::Green,
            };
            occ.set(x, z, kind, true);
        }
    }
    let mut z = bailey.min_z + 8;
    while z + 10 <= bailey.max_z - 8 {
        let mut x = bailey.min_x + 8;
        while x + 10 <= bailey.max_x - 8 {
            let kind = if rng.chance(1, 2) {
                BuildingKind::StiltHouse
            } else {
                BuildingKind::Cottage
            };
            let (w, d) = kind.size();
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            if castle.keep.inflate(2).intersects(rect) || castle.hall.inflate(2).intersects(rect) {
                x += 12;
                continue;
            }
            if castle
                .keep_masses
                .iter()
                .any(|mass| mass.spec.bounds().inflate(1).intersects(rect))
            {
                x += 12;
                continue;
            }
            let mut blocked = false;
            for zz in rect.min_z..=rect.max_z {
                for xx in rect.min_x..=rect.max_x {
                    if occ.kind(xx, zz).is_castle()
                        && !matches!(
                            occ.kind(xx, zz),
                            CellKind::CastleCourt
                                | CellKind::Green
                                | CellKind::Hedge
                                | CellKind::HerbGarden
                                | CellKind::Plaza
                        )
                    {
                        blocked = true;
                    }
                }
            }
            if !blocked && occ.building_clearance(rect, Occupancy::LOT_CLEARANCE) {
                for zz in rect.min_z..=rect.max_z {
                    for xx in rect.min_x..=rect.max_x {
                        if matches!(
                            occ.kind(xx, zz),
                            CellKind::CastleCourt
                                | CellKind::Green
                                | CellKind::Hedge
                                | CellKind::HerbGarden
                                | CellKind::Plaza
                        ) {
                            occ.set(xx, zz, CellKind::Empty, true);
                        }
                    }
                }
                let facing = facing_toward_road(occ, rect).unwrap_or(Dir::South);
                let _ = force_lot_spaced(occ, grid, lots, seed, kind, rect, facing);
            }
            x += 12;
        }
        z += 12;
    }
}

fn rect_hits_keep_court(occ: &Occupancy, rect: Rect) -> bool {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if occ.kind(x, z).is_castle() {
                return true;
            }
        }
    }
    false
}

fn crafts_row(inner: Rect, outer: Rect, gate: Dir) -> Rect {
    match gate {
        Dir::South => Rect::new(
            inner.min_x + 4,
            inner.max_z - 24,
            inner.max_x - 4,
            outer.max_z - 6,
        ),
        Dir::North => Rect::new(
            inner.min_x + 4,
            outer.min_z + 6,
            inner.max_x - 4,
            inner.min_z + 24,
        ),
        Dir::East => Rect::new(
            inner.max_x - 24,
            inner.min_z + 4,
            outer.max_x - 6,
            inner.max_z - 4,
        ),
        Dir::West => Rect::new(
            outer.min_x + 6,
            inner.min_z + 4,
            inner.min_x + 24,
            inner.max_z - 4,
        ),
    }
}

fn uphill_band(inner: Rect, gate: Dir) -> Rect {
    match gate {
        Dir::South => Rect::new(
            inner.min_x + 4,
            inner.min_z + 2,
            inner.max_x - 4,
            inner.min_z + inner.depth() / 3,
        ),
        Dir::North => Rect::new(
            inner.min_x + 4,
            inner.max_z - inner.depth() / 3,
            inner.max_x - 4,
            inner.max_z - 2,
        ),
        Dir::East => Rect::new(
            inner.min_x + 2,
            inner.min_z + 4,
            inner.min_x + inner.width() / 3,
            inner.max_z - 4,
        ),
        Dir::West => Rect::new(
            inner.max_x - inner.width() / 3,
            inner.min_z + 4,
            inner.max_x - 2,
            inner.max_z - 4,
        ),
    }
}

fn downhill_band(outer: Rect, gate: Dir, depth: i32) -> Rect {
    match gate {
        Dir::South => Rect::new(
            outer.min_x + 6,
            outer.max_z - depth,
            outer.max_x - 6,
            outer.max_z - 4,
        ),
        Dir::North => Rect::new(
            outer.min_x + 6,
            outer.min_z + 4,
            outer.max_x - 6,
            outer.min_z + depth,
        ),
        Dir::East => Rect::new(
            outer.max_x - depth,
            outer.min_z + 6,
            outer.max_x - 4,
            outer.max_z - 6,
        ),
        Dir::West => Rect::new(
            outer.min_x + 4,
            outer.min_z + 6,
            outer.min_x + depth,
            outer.max_z - 6,
        ),
    }
}

fn pack_district(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    rect: Rect,
    kinds: &[BuildingKind],
    rng: &mut TownRng,
    cap: usize,
) {
    if rect.width() < 8 || rect.depth() < 8 {
        return;
    }
    let mut placed = 0;
    let mut z = rect.min_z + 2;
    while z <= rect.max_z - 2 && placed < cap {
        let mut x = rect.min_x + 2;
        while x <= rect.max_x - 2 && placed < cap {
            let Some(&kind) = rng.choose(kinds) else {
                x += 6;
                continue;
            };
            let (w, d) = kind.size();
            let lot_rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += w.max(6);
            if !rect.contains(lot_rect.max_x, lot_rect.max_z) {
                continue;
            }
            if rect_hits_keep_court(occ, lot_rect)
                || matches!(occ.kind(lot_rect.min_x, lot_rect.min_z), CellKind::WindSail)
            {
                continue;
            }
            let facing = facing_toward_road(occ, lot_rect).unwrap_or(Dir::South);
            if try_lot_spaced(occ, grid, lots, seed, kind, lot_rect, facing).is_some() {
                placed += 1;
            }
        }
        z += 8;
    }
}

fn paint_noble_gardens(occ: &mut Occupancy, rect: Rect) {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if occ.kind(x, z) != CellKind::Empty {
                continue;
            }
            let mix = (x.wrapping_mul(7) + z.wrapping_mul(13)).rem_euclid(5);
            if mix == 0 {
                occ.set(x, z, CellKind::Hedge, false);
            } else {
                occ.set(x, z, CellKind::Green, false);
            }
        }
    }
}

fn paint_capital_districts(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    inner: Rect,
    outer: Rect,
    market: Rect,
    castle: Rect,
    gate: Dir,
    palette: PaletteKind,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let market_q = Rect::new(
        market.min_x - 8,
        market.min_z - 8,
        market.max_x + 8,
        market.max_z + 8,
    );
    scenes.push(Scene {
        kind: SceneKind::MarketQuarter,
        rect: market_q,
    });

    let crafts = crafts_row(inner, outer, gate);
    let crafts_kinds: &[BuildingKind] = match palette {
        PaletteKind::Sandstone => &[
            BuildingKind::Blacksmith,
            BuildingKind::Barn,
            BuildingKind::Cottage,
            BuildingKind::Townhouse,
        ],
        _ => &[
            BuildingKind::Blacksmith,
            BuildingKind::Blacksmith,
            BuildingKind::Barn,
            BuildingKind::Cottage,
            BuildingKind::Timber,
        ],
    };
    pack_district(occ, grid, lots, seed, crafts, crafts_kinds, rng, 10);
    scenes.push(Scene {
        kind: SceneKind::CraftsmenRow,
        rect: crafts,
    });

    let mut noble = uphill_band(inner, gate);
    if noble.intersects(castle) {
        noble = clip_off_castle(noble, castle.inflate(2), gate);
    }
    let noble_kinds: &[BuildingKind] = match palette {
        PaletteKind::Sandstone => &[BuildingKind::Townhouse, BuildingKind::Townhouse],
        _ => &[
            BuildingKind::Townhouse,
            BuildingKind::Townhouse,
            BuildingKind::Timber,
        ],
    };
    pack_district(occ, grid, lots, seed, noble, noble_kinds, rng, 8);
    paint_noble_gardens(occ, noble);
    if noble.width() >= 10 && noble.depth() >= 8 {
        scenes.push(Scene {
            kind: SceneKind::NobleQuarter,
            rect: noble,
        });
    }

    let docks = downhill_band(outer, gate, 36);
    let dock_kinds: &[BuildingKind] = match palette {
        PaletteKind::Sandstone => &[
            BuildingKind::Tavern,
            BuildingKind::Barn,
            BuildingKind::Cottage,
            BuildingKind::Townhouse,
        ],
        _ => &[
            BuildingKind::Tavern,
            BuildingKind::Barn,
            BuildingKind::Cottage,
            BuildingKind::Timber,
        ],
    };
    pack_district(occ, grid, lots, seed, docks, dock_kinds, rng, 8);
    if docks.width() >= 10 && docks.depth() >= 8 {
        scenes.push(Scene {
            kind: SceneKind::DocksQuarter,
            rect: docks,
        });
    }
}

fn is_road_kind(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Road
            | CellKind::RoadStairN
            | CellKind::RoadStairS
            | CellKind::RoadStairE
            | CellKind::RoadStairW
            | CellKind::Bridge
    )
}

fn packable_city_lot(
    occ: &Occupancy,
    grid: &HeightGrid,
    town: Rect,
    market: Rect,
    rect: Rect,
) -> bool {
    if !town.contains(rect.min_x, rect.min_z) || !town.contains(rect.max_x, rect.max_z) {
        return false;
    }
    let edge = (rect.min_x - town.min_x)
        .min(town.max_x - rect.max_x)
        .min(rect.min_z - town.min_z)
        .min(town.max_z - rect.max_z);
    if edge <= 2 {
        return false;
    }
    if market.inflate(2).intersects(rect) {
        return false;
    }
    if rect_hits_keep_court(occ, rect) {
        return false;
    }
    if !occ.building_clearance(rect, Occupancy::LOT_CLEARANCE) {
        return false;
    }
    if !grid.rect_is_buildable(rect) {
        return false;
    }
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if !matches!(
                occ.kind(x, z),
                CellKind::Empty
                    | CellKind::Green
                    | CellKind::Hedge
                    | CellKind::Farm
                    | CellKind::FarmEdge
            ) {
                return false;
            }
            if near_gothic_pack(occ, x, z) {
                return false;
            }
        }
    }
    true
}

fn near_gothic_pack(occ: &Occupancy, x: i32, z: i32) -> bool {
    for dz in -2..=2 {
        for dx in -2..=2 {
            if matches!(
                occ.kind(x + dx, z + dz),
                CellKind::CathedralNave
                    | CellKind::CathedralTransept
                    | CellKind::CathedralChoir
                    | CellKind::CathedralTower
                    | CellKind::CathedralButtress
            ) {
                return true;
            }
        }
    }
    false
}

/// Wall-to-wall 2–3 storey jettied houses along lanes, then leftover gardens
/// and a few small squares. Aimed at well over 60% built cover inside the wall.
fn pack_jettied_city(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    market: Rect,
    palette: PaletteKind,
    rng: &mut TownRng,
) {
    let kinds: &[BuildingKind] = match palette {
        PaletteKind::Sandstone => &[
            BuildingKind::Townhouse,
            BuildingKind::Townhouse,
            BuildingKind::Townhouse,
        ],
        PaletteKind::Spruce => &[
            BuildingKind::Timber,
            BuildingKind::Townhouse,
            BuildingKind::Timber,
        ],
        PaletteKind::Oak => &[
            BuildingKind::Townhouse,
            BuildingKind::Townhouse,
            BuildingKind::Timber,
        ],
        PaletteKind::Mangrove => &[
            BuildingKind::StiltHouse,
            BuildingKind::StiltHouse,
            BuildingKind::Cottage,
        ],
    };
    let cap = lots.len() + 280;
    let mut z = town.min_z + 2;
    while z <= town.max_z - 2 && lots.len() < cap {
        let mut x = town.min_x + 2;
        while x <= town.max_x - 2 && lots.len() < cap {
            if !is_road_kind(occ.kind(x, z)) {
                x += 1;
                continue;
            }
            let Some(&kind) = rng.choose(kinds) else {
                x += 1;
                continue;
            };
            let (w, d) = kind.size();
            for dir in Dir::ALL {
                let ox = x + dir.dx() * (w / 2 + 4);
                let oz = z + dir.dz() * (d / 2 + 4);
                let rect = Rect::new(
                    ox - w / 2,
                    oz - d / 2,
                    ox - w / 2 + w - 1,
                    oz - d / 2 + d - 1,
                );
                if !packable_city_lot(occ, grid, town, market, rect) {
                    continue;
                }
                if try_lot_spaced(occ, grid, lots, seed, kind, rect, dir.opposite()).is_some() {
                    break;
                }
            }
            x += 8;
        }
        z += 7;
    }
    let mut z = town.min_z + 3;
    while z + 10 <= town.max_z - 2 && lots.len() < cap {
        let mut x = town.min_x + 3;
        while x + 11 <= town.max_x - 2 && lots.len() < cap {
            let Some(&kind) = rng.choose(kinds) else {
                x += 11;
                continue;
            };
            let (mut w, mut d) = kind.size();
            if rng.chance(1, 3) {
                std::mem::swap(&mut w, &mut d);
            }
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            if packable_city_lot(occ, grid, town, market, rect)
                && occ.building_clearance(rect, Occupancy::LOT_CLEARANCE)
            {
                let facing = facing_toward_road(occ, rect).unwrap_or(Dir::South);
                let _ = try_lot_spaced(occ, grid, lots, seed, kind, rect, facing);
            }
            x += w.max(11);
        }
        z += 10;
    }
    paint_small_squares(occ, town, market);
    paint_hedges_and_gardens(occ, town);
}

fn paint_extramural(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    gate: Dir,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let start = wall_gate(town, gate);
    let mut cover = Rect::new(start.0, start.1, start.0, start.1);
    let mut placed = 0;
    let facing = gate.opposite();
    let (hw, hd) = BuildingKind::Church.size();
    let hospital = extramural_rect(start, gate, 22, 0, hw, hd);
    if !town.inflate(6).intersects(hospital)
        && force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Church,
            hospital,
            facing,
        )
        .is_some()
    {
        cover = union(cover, hospital);
        placed += 1;
    }
    let (bw, bd) = BuildingKind::Barn.size();
    let tannery = find_tannery_site(occ, grid, town, start, gate)
        .unwrap_or_else(|| extramural_rect(start, gate, 32, 12, bw, bd));
    if !town.inflate(6).intersects(tannery)
        && (try_lot(occ, grid, lots, seed, BuildingKind::Barn, tannery, facing).is_some()
            || force_lot(occ, grid, lots, seed, BuildingKind::Barn, tannery, facing).is_some())
    {
        cover = union(cover, tannery);
        placed += 1;
    }
    let (cw, cd) = BuildingKind::Cottage.size();
    for i in 0..12 {
        let dist = 14 + i * 5 + rng.gen_range(0, 3);
        let side = if rng.chance(1, 2) { 10 } else { -11 };
        let rect = extramural_rect(start, gate, dist, side, cw, cd);
        if town.inflate(6).intersects(rect) {
            continue;
        }
        let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
        if hi - lo > crate::height::MAX_LOT_RELIEF {
            continue;
        }
        if try_lot(occ, grid, lots, seed, BuildingKind::Cottage, rect, facing).is_some()
            || force_lot(occ, grid, lots, seed, BuildingKind::Cottage, rect, facing).is_some()
        {
            cover = union(cover, rect);
            placed += 1;
        }
    }
    if placed >= 2 {
        scenes.push(Scene {
            kind: SceneKind::Extramural,
            rect: cover.inflate(4),
        });
    }
}

fn extramural_rect(start: (i32, i32), gate: Dir, dist: i32, side: i32, w: i32, d: i32) -> Rect {
    let along = match gate {
        Dir::North | Dir::South => (side, 0),
        Dir::East | Dir::West => (0, side),
    };
    let x = start.0 + gate.dx() * dist + along.0;
    let z = start.1 + gate.dz() * dist + along.1;
    match gate {
        Dir::South => Rect::new(x - w / 2, z, x - w / 2 + w - 1, z + d - 1),
        Dir::North => Rect::new(x - w / 2, z - d + 1, x - w / 2 + w - 1, z),
        Dir::East => Rect::new(x, z - d / 2, x + w - 1, z - d / 2 + d - 1),
        Dir::West => Rect::new(x - w + 1, z - d / 2, x, z - d / 2 + d - 1),
    }
}

fn find_tannery_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    town: Rect,
    start: (i32, i32),
    gate: Dir,
) -> Option<Rect> {
    let (w, d) = BuildingKind::Barn.size();
    let mut best = None;
    let mut best_s = i32::MIN;
    for dist in 14..48 {
        for side in [-12, -6, 6, 12] {
            let (ox, oz) = match gate {
                Dir::North | Dir::South => (side, 0),
                Dir::East | Dir::West => (0, side),
            };
            let x = start.0 + gate.dx() * dist + ox;
            let z = start.1 + gate.dz() * dist + oz;
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            if town.inflate(4).intersects(rect) {
                continue;
            }
            if !occ.bounds.contains(rect.min_x, rect.min_z)
                || !occ.bounds.contains(rect.max_x, rect.max_z)
            {
                continue;
            }
            if !grid.rect_is_dry(rect) {
                continue;
            }
            let mut wet = 0;
            for dz in -4..=d + 3 {
                for dx in -4..=w + 3 {
                    if !grid.is_dry(x + dx, z + dz) {
                        wet += 1;
                    }
                }
            }
            if wet < 4 {
                continue;
            }
            let score = wet * 4 - dist;
            if score > best_s {
                best_s = score;
                best = Some(rect);
            }
        }
    }
    best
}

fn paint_small_squares(occ: &mut Occupancy, town: Rect, market: Rect) {
    let mut painted = 0;
    let mut z = town.min_z + 4;
    while z + 6 <= town.max_z - 4 && painted < 14 {
        let mut x = town.min_x + 4;
        while x + 6 <= town.max_x - 4 && painted < 14 {
            let rect = Rect::new(x, z, x + 6, z + 6);
            x += 14;
            if market.inflate(4).intersects(rect) {
                continue;
            }
            let mut empty = 0;
            let mut n = 0;
            let mut road = false;
            for zz in rect.min_z..=rect.max_z {
                for xx in rect.min_x..=rect.max_x {
                    n += 1;
                    let kind = occ.kind(xx, zz);
                    if kind == CellKind::Empty {
                        empty += 1;
                    }
                    if is_road_kind(kind) {
                        road = true;
                    }
                }
            }
            if road || empty * 5 < n * 4 {
                continue;
            }
            for zz in rect.min_z..=rect.max_z {
                for xx in rect.min_x..=rect.max_x {
                    if occ.kind(xx, zz) == CellKind::Empty {
                        occ.set(xx, zz, CellKind::Plaza, true);
                    }
                }
            }
            painted += 1;
        }
        z += 14;
    }
}

fn facing_toward_road(occ: &Occupancy, rect: Rect) -> Option<Dir> {
    let (cx, cz) = rect.center();
    for dist in 2..=8 {
        for dir in Dir::ALL {
            let x = cx + dir.dx() * dist;
            let z = cz + dir.dz() * dist;
            if matches!(
                occ.kind(x, z),
                CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
                    | CellKind::Market
            ) {
                return Some(dir);
            }
        }
    }
    None
}

fn place_farms(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    castle: Rect,
    rng: &mut TownRng,
) {
    let ring = town.inflate(36);
    let mut placed = 0;
    let mut z = ring.min_z;
    while z < ring.max_z && placed < 8 {
        let mut x = ring.min_x;
        while x < ring.max_x && placed < 8 {
            let rect = Rect::new(x, z, x + 18, z + 12);
            if castle.inflate(8).intersects(rect) || town.intersects(rect) {
                x += 20;
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let dry = lo > grid.sea_level + 1;
            let gentle = hi - lo <= 6;
            if dry && gentle && occ.is_free(rect) && rng.chance(2, 3) {
                occ.fill(rect.deflate(1), CellKind::Farm, false);
                occ.fill(rect, CellKind::FarmEdge, false);
                occ.fill(rect.deflate(1), CellKind::Farm, true);
                placed += 1;
            }
            x += 22;
        }
        z += 16;
    }
}

fn paint_water_uses(occ: &mut Occupancy, grid: &HeightGrid, bounds: Rect, castle: Rect) {
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if grid.is_dry(x, z) {
                continue;
            }
            let kind = occ.kind(x, z);
            if castle.contains(x, z)
                && !matches!(
                    kind,
                    CellKind::Empty
                        | CellKind::Harbor
                        | CellKind::Dock
                        | CellKind::CastleMoat
                        | CellKind::Bridge
                )
            {
                continue;
            }
            match kind {
                CellKind::Empty
                | CellKind::Green
                | CellKind::Farm
                | CellKind::FarmEdge
                | CellKind::Orchard
                | CellKind::Pasture
                | CellKind::Grave
                | CellKind::Plaza
                | CellKind::Fountain
                | CellKind::WindSail
                | CellKind::FieldWall
                | CellKind::Hedge
                | CellKind::CityDitch => {
                    let dock = Dir::ALL.iter().any(|dir| {
                        let n = occ.kind(x + dir.dx(), z + dir.dz());
                        matches!(
                            n,
                            CellKind::Road
                                | CellKind::RoadStairN
                                | CellKind::RoadStairS
                                | CellKind::RoadStairE
                                | CellKind::RoadStairW
                                | CellKind::Market
                                | CellKind::Building
                                | CellKind::TownGate
                        )
                    });
                    occ.set(
                        x,
                        z,
                        if dock {
                            CellKind::Dock
                        } else {
                            CellKind::Harbor
                        },
                        true,
                    );
                }
                CellKind::Road
                | CellKind::RoadStairN
                | CellKind::RoadStairS
                | CellKind::RoadStairE
                | CellKind::RoadStairW => {
                    occ.set(x, z, CellKind::Bridge, true);
                }
                CellKind::Eave | CellKind::Shrine => {
                    occ.set(x, z, CellKind::Harbor, true);
                }
                CellKind::Building => {}
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::height::HeightGrid;
    use crate::town::town_in_cell;

    #[test]
    fn plan_is_deterministic_and_castle_is_large() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            6,
        );
        let a = build_plan(20_261_025, origin, grid.clone(), PaletteKind::Oak);
        let b = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert_eq!(a.castle.bounds, b.castle.bounds);
        assert_eq!(a.well, b.well);
        assert_eq!(a.lots.len(), b.lots.len());
        let (w, d) = a.castle_footprint();
        assert!(w >= 128, "castle width {w}");
        assert!(d >= 128, "castle depth {d}");
        assert_eq!(a.occ.kind(a.well.0, a.well.1), CellKind::Well);
        let keep = a.castle.keep.center();
        let col_a = a.planned_column(keep.0, keep.1);
        let col_b = b.planned_column(keep.0, keep.1);
        assert!(!col_a.is_empty(), "keep column should have intended blocks");
        assert_eq!(col_a, col_b);
        let sample = col_a[col_a.len() / 2];
        assert_eq!(
            a.planned_block(sample.x, sample.y, sample.z)
                .map(|p| p.state),
            Some(sample.state)
        );
        assert_eq!(
            a.planned_at(pumpkin_util::math::position::BlockPos::new(
                sample.x, sample.y, sample.z
            ))
            .map(|p| p.state),
            Some(sample.state)
        );
        assert!(a.planned_keep_blocks().len() >= col_a.len());
        let lot = a.lots.first().expect("town should have a building lot");
        let house = a.planned_building_blocks(lot.id);
        assert!(
            !house.is_empty(),
            "civilian lot {} should have intended blocks",
            lot.id
        );
        assert_eq!(house, a.planned_blocks_in(lot.rect));
        let mid = house[house.len() / 2];
        assert_eq!(
            a.planned_block(mid.x, mid.y, mid.z).map(|p| p.state),
            Some(mid.state)
        );
    }

    #[test]
    fn lots_stay_on_dry_land() {
        let origin = town_in_cell(5, 0, 0);
        let mut grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            58,
            24,
            10,
        );
        grid.sea_level = 63;
        let plan = build_plan(5, origin, grid, PaletteKind::Oak);
        for lot in &plan.lots {
            assert!(
                plan.heights.rect_is_dry(lot.rect),
                "lot {} sited on water",
                lot.id
            );
        }
        for z in plan.bounds.min_z..=plan.bounds.max_z {
            for x in plan.bounds.min_x..=plan.bounds.max_x {
                if matches!(
                    plan.occ.kind(x, z),
                    CellKind::Building
                        | CellKind::Farm
                        | CellKind::Orchard
                        | CellKind::Pasture
                        | CellKind::Grave
                ) {
                    assert!(
                        plan.heights.is_dry(x, z)
                            || matches!(
                                plan.occ.kind(x, z),
                                CellKind::Harbor | CellKind::Dock | CellKind::Bridge
                            ),
                        "occupied wet column {x},{z} is not a water use"
                    );
                }
            }
        }
        let town_dry = plan.heights.dry_ratio(
            plan.market.min_x - 8,
            plan.market.min_z - 8,
            plan.market.max_x + 8,
            plan.market.max_z + 8,
        );
        assert!(
            town_dry >= 70,
            "market neighborhood should be mostly dry, got {town_dry}"
        );
    }

    #[test]
    fn outbound_roads_meet_the_cell_border() {
        let seed = 7u64;
        let origin = town_in_cell(seed, 0, 0);
        let grid = HeightGrid::synthetic_slope(0, 0, CELL_SIZE, CELL_SIZE, 8, 70, 2, 1);
        let plan = build_plan(seed, origin, grid, PaletteKind::Oak);
        let neighbor = town_in_cell(seed, 1, 0);
        let cross = border_crossing(seed, origin, neighbor);
        let goal = border_goal(origin, neighbor, cross);
        let mut found = false;
        for dz in -4..=4 {
            for dx in -4..=4 {
                let x = goal.0 + dx;
                let z = goal.1 + dz;
                let kind = plan
                    .border_roads
                    .get(&(x, z))
                    .copied()
                    .unwrap_or_else(|| plan.occ.kind(x, z));
                if matches!(
                    kind,
                    CellKind::Road
                        | CellKind::RoadStairN
                        | CellKind::RoadStairS
                        | CellKind::RoadStairE
                        | CellKind::RoadStairW
                ) {
                    found = true;
                }
            }
        }
        assert!(
            found,
            "expected a stitched road at the hashed crossing {goal:?}"
        );
        assert_eq!(cross.0, CELL_SIZE);
    }

    #[test]
    fn cached_plan_does_not_generate() {
        assert!(cached_plan(9_999_001, 0, 0).is_none());
        assert!(cached_town_info(9_999_001, 0, 0).is_none());
    }

    #[test]
    fn town_info_disk_round_trip_without_regenerating() {
        let dir = std::env::temp_dir().join(format!(
            "kingdoms-plans-test-{}-{}",
            std::process::id(),
            9_999_002
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        bind_plans_dir_for_test(dir.clone());
        let origin = town_in_cell(9_999_002, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            6,
        );
        let plan = Arc::new(build_plan(9_999_002, origin, grid, PaletteKind::Oak));
        remember_plan_for_test(Arc::clone(&plan));
        forget_memory_for_test(9_999_002, 0, 0);
        assert!(cached_plan(9_999_002, 0, 0).is_none());
        let info = cached_town_info(9_999_002, 0, 0).expect("disk snapshot");
        assert_eq!(info.id, "9999002:0:0");
        assert_eq!(info.cell, [0, 0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_plan_cache_version_is_ignored() {
        assert_eq!(PLAN_CACHE_VERSION, 51);
        let dir = std::env::temp_dir().join(format!(
            "kingdoms-plans-test-{}-{}",
            std::process::id(),
            9_999_003
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        bind_plans_dir_for_test(dir.clone());
        let origin = town_in_cell(9_999_003, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            6,
        );
        let plan = Arc::new(build_plan(9_999_003, origin, grid, PaletteKind::Oak));
        let info = TownInfo::from_plan(&plan);
        let path = dir.join("9999003_0_0.json");
        let stale = PlanCacheFile {
            version: 1,
            info: info.clone(),
        };
        std::fs::write(&path, serde_json::to_vec(&stale).unwrap()).unwrap();
        forget_memory_for_test(9_999_003, 0, 0);
        assert!(cached_town_info(9_999_003, 0, 0).is_none());
        std::fs::write(&path, info.to_json().unwrap()).unwrap();
        forget_memory_for_test(9_999_003, 0, 0);
        assert!(cached_town_info(9_999_003, 0, 0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_town_lots_keep_lot_clearance() {
        let cases = [
            (20_261_025u64, PaletteKind::Oak),
            (7, PaletteKind::Spruce),
            (314_159, PaletteKind::Sandstone),
            (23, PaletteKind::Mangrove),
        ];
        for (seed, palette) in cases {
            let origin = town_in_cell(seed, 0, 0);
            let grid = if palette == PaletteKind::Mangrove {
                HeightGrid::synthetic_marsh(
                    origin.x - 360,
                    origin.z - 360,
                    origin.x + 360,
                    origin.z + 360,
                    8,
                    66,
                    58,
                )
            } else {
                HeightGrid::synthetic_slope(
                    origin.x - 360,
                    origin.z - 360,
                    origin.x + 360,
                    origin.z + 360,
                    8,
                    80,
                    18,
                    6,
                )
            };
            let plan = build_plan(seed, origin, grid, palette);
            let in_town: Vec<&Lot> = plan
                .lots
                .iter()
                .filter(|lot| plan.town.contains_rect(lot.rect))
                .collect();
            let mut gaps = Vec::new();
            let mut pairs = 0usize;
            for i in 0..in_town.len() {
                let mut best = i32::MAX;
                for j in 0..in_town.len() {
                    if i == j {
                        continue;
                    }
                    let gap = rect_chebyshev_gap(in_town[i].rect, in_town[j].rect);
                    if i < j && gap <= 0 {
                        pairs += 1;
                    }
                    best = best.min(gap);
                }
                if best < i32::MAX {
                    gaps.push(best);
                }
            }
            gaps.sort_unstable();
            let median = if gaps.is_empty() {
                0
            } else {
                gaps[gaps.len() / 2]
            };
            assert_eq!(
                pairs,
                0,
                "{palette:?} in-town touching pairs {pairs} (lots {})",
                in_town.len()
            );
            assert!(
                median >= Occupancy::LOT_CLEARANCE,
                "{palette:?} in-town gap median {median} lots {}",
                in_town.len()
            );
            let mut hinter_pairs = 0usize;
            for i in 0..plan.lots.len() {
                if plan.town.contains_rect(plan.lots[i].rect) {
                    continue;
                }
                for j in (i + 1)..plan.lots.len() {
                    if plan.town.contains_rect(plan.lots[j].rect) {
                        continue;
                    }
                    if rect_chebyshev_gap(plan.lots[i].rect, plan.lots[j].rect) > 0 {
                        continue;
                    }
                    let share = plan.scenes.iter().any(|scene| {
                        scene.rect.intersects(plan.lots[i].rect)
                            && scene.rect.intersects(plan.lots[j].rect)
                    });
                    if !share {
                        hinter_pairs += 1;
                    }
                }
            }
            assert_eq!(
                hinter_pairs, 0,
                "{palette:?} hinterland non-scene touching pairs {hinter_pairs}"
            );
            if palette == PaletteKind::Mangrove {
                let mut streets = Vec::new();
                for z in plan.town.min_z..=plan.town.max_z {
                    for x in plan.town.min_x..=plan.town.max_x {
                        if !plan.occ.kind(x, z).is_road_surface() {
                            continue;
                        }
                        let mut horiz = 1;
                        let mut t = 1;
                        while plan.occ.kind(x + t, z).is_road_surface() && t < 48 {
                            horiz += 1;
                            t += 1;
                        }
                        t = 1;
                        while plan.occ.kind(x - t, z).is_road_surface() && t < 48 {
                            horiz += 1;
                            t += 1;
                        }
                        let mut vert = 1;
                        t = 1;
                        while plan.occ.kind(x, z + t).is_road_surface() && t < 48 {
                            vert += 1;
                            t += 1;
                        }
                        t = 1;
                        while plan.occ.kind(x, z - t).is_road_surface() && t < 48 {
                            vert += 1;
                            t += 1;
                        }
                        streets.push(horiz.min(vert));
                    }
                }
                streets.sort_unstable();
                let median_street = if streets.is_empty() {
                    0
                } else {
                    streets[streets.len() / 2]
                };
                assert!(
                    median_street >= 4,
                    "stilt in-town street median {median_street}"
                );
            }
        }
    }

    #[test]
    #[expect(
        clippy::print_stderr,
        reason = "per-seed in-town counts for hillside packing"
    )]
    fn hilly_seeds_follow_grade_and_spacing() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::sync::Arc;

        for (seed, cell_x, cell_z) in crate::render::hilly_theme_cases() {
            let boxed = get_world_gen(
                Seed(seed),
                Dimension::OVERWORLD,
                false,
                Vec::new(),
                String::new(),
            );
            let world_gen = Arc::from(boxed);
            crate::height::register_world_gen(Arc::clone(&world_gen));
            let plan = plan_for(seed, cell_x, cell_z, &world_gen);
            let (w, d) = plan.castle_footprint();
            assert!(w >= 128 && d >= 128, "seed {seed} castle {w}x{d}");
            let mut max_cut = 0i32;
            let mut max_fill = 0i32;
            let mut over = 0usize;
            for lot in &plan.lots {
                if lot.kind == BuildingKind::Stall {
                    continue;
                }
                let wet_stilt = matches!(
                    lot.kind,
                    BuildingKind::StiltHouse | BuildingKind::FishMarket
                ) && plan
                    .heights
                    .height(lot.rect.center().0, lot.rect.center().1)
                    <= plan.heights.sea_level;
                if wet_stilt {
                    continue;
                }
                let mut cut = 0;
                let mut fill = 0;
                for z in lot.rect.min_z..=lot.rect.max_z {
                    for x in lot.rect.min_x..=lot.rect.max_x {
                        let height = plan.heights.height(x, z);
                        if plan.palette.is_stilt() && height <= plan.heights.sea_level {
                            continue;
                        }
                        let ground = height - 1;
                        let floor = crate::stamp::lot_stamp_floor(&plan, lot, x, z);
                        cut = cut.max((ground - floor).max(0));
                        fill = fill.max((floor - ground).max(0));
                    }
                }
                max_cut = max_cut.max(cut);
                max_fill = max_fill.max(fill);
                if cut > 3 || fill > 3 {
                    over += 1;
                }
            }
            assert!(
                max_cut <= 3 && max_fill <= 3,
                "seed {seed} cell {cell_x},{cell_z} lot cut/fill {max_cut}/{max_fill}"
            );
            assert_eq!(over, 0, "seed {seed} lots over cut/fill");
            let in_town: Vec<&Lot> = plan
                .lots
                .iter()
                .filter(|lot| plan.town.contains_rect(lot.rect))
                .collect();
            let mut gaps = Vec::new();
            let mut pairs = 0usize;
            for i in 0..in_town.len() {
                let mut best = i32::MAX;
                for j in 0..in_town.len() {
                    if i == j {
                        continue;
                    }
                    let gap = rect_chebyshev_gap(in_town[i].rect, in_town[j].rect);
                    if i < j && gap <= 0 {
                        pairs += 1;
                    }
                    best = best.min(gap);
                }
                if best < i32::MAX {
                    gaps.push(best);
                }
            }
            gaps.sort_unstable();
            let median = if gaps.is_empty() {
                0
            } else {
                gaps[gaps.len() / 2]
            };
            let min_gap = gaps.first().copied().unwrap_or(0);
            let mut satellite = i32::MAX;
            for scene in &plan.scenes {
                if matches!(
                    scene.kind,
                    crate::scenes::SceneKind::Plaza | crate::scenes::SceneKind::MarketQuarter
                ) {
                    continue;
                }
                let d = rect_chebyshev_gap(plan.town, scene.rect);
                if d > 0 {
                    satellite = satellite.min(d);
                }
            }
            eprintln!(
                "seed {seed} in_town {} total_lots {} slope_rej {} town {}x{} relief {}",
                in_town.len(),
                plan.lots.len(),
                plan.slope_rejects,
                plan.town.width(),
                plan.town.depth(),
                plan.heights.rect_relief(plan.town),
            );
            let min_lots = if seed == 3 { 28 } else { 8 };
            assert!(
                in_town.len() >= min_lots,
                "seed {seed} only {} in-town lots (want {min_lots})",
                in_town.len()
            );
            assert_eq!(
                pairs,
                0,
                "seed {seed} in-town touching pairs {pairs} lots {}",
                in_town.len()
            );
            assert!(
                in_town.len() <= 1 || median >= Occupancy::LOT_CLEARANCE,
                "seed {seed} in-town gap median {median} lots {}",
                in_town.len()
            );
            let mut streets = Vec::new();
            for z in plan.town.min_z..=plan.town.max_z {
                for x in plan.town.min_x..=plan.town.max_x {
                    if !plan.occ.kind(x, z).is_road_surface() {
                        continue;
                    }
                    let mut horiz = 1;
                    let mut t = 1;
                    while plan.occ.kind(x + t, z).is_road_surface() && t < 48 {
                        horiz += 1;
                        t += 1;
                    }
                    t = 1;
                    while plan.occ.kind(x - t, z).is_road_surface() && t < 48 {
                        horiz += 1;
                        t += 1;
                    }
                    let mut vert = 1;
                    t = 1;
                    while plan.occ.kind(x, z + t).is_road_surface() && t < 48 {
                        vert += 1;
                        t += 1;
                    }
                    t = 1;
                    while plan.occ.kind(x, z - t).is_road_surface() && t < 48 {
                        vert += 1;
                        t += 1;
                    }
                    streets.push(horiz.min(vert));
                }
            }
            streets.sort_unstable();
            let median_street = if streets.is_empty() {
                0
            } else {
                streets[streets.len() / 2]
            };
            assert!(
                (4..=5).contains(&median) || median >= Occupancy::LOT_CLEARANCE,
                "seed {seed} gap median {median} min {min_gap} slope_rej {} sat {} relief {}",
                plan.slope_rejects,
                if satellite == i32::MAX { 0 } else { satellite },
                plan.heights.rect_relief(plan.town),
            );
            assert!(
                median_street >= 4,
                "seed {seed} street median {median_street}"
            );
        }
    }

    /// Occupancy fingerprint of `build_plan(20_261_025, cell 0, Oak slope)`.
    /// When plan output changes, bump [`PLAN_CACHE_VERSION`] (and this pair).
    const PLAN_LAYOUT_VERSION: u32 = 51;
    const PLAN_LAYOUT_HASH: u64 = 0x5648_faee_acf0_1956;

    #[test]
    fn plan_cache_version_tracks_layout() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            6,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert_eq!(
            plan.occ.kind(plan.castle.flag.0, plan.castle.flag.1),
            crate::cells::CellKind::FlagPlinth,
            "flag plinth must be stamped into occupancy"
        );
        assert!(
            !plan
                .castle
                .gatehouse
                .contains(plan.castle.flag.0, plan.castle.flag.1),
            "flag must not sit in the gatehouse"
        );
        assert!(
            plan.castle
                .keep_mass_at(plan.castle.flag.0, plan.castle.flag.1)
                .is_none(),
            "flag must not sit inside a keep mass flag={:?}",
            plan.castle.flag
        );
        let (kx, kz) = plan.castle.keep.center();
        let (hx, hz) = plan.castle.hall.center();
        let (fx, fz) = plan.castle.flag;
        let near_keep = (fx - kx).abs().max((fz - kz).abs()) <= 18;
        let near_hall = (fx - hx).abs().max((fz - hz).abs()) <= 18;
        assert!(
            near_keep && near_hall,
            "flag must sit on the keep-hall court flag={:?} keep_c={:?} hall_c={:?}",
            plan.castle.flag,
            (kx, kz),
            (hx, hz),
        );
        let hash = plan.layout_fingerprint();
        assert_eq!(
            PLAN_CACHE_VERSION, PLAN_LAYOUT_VERSION,
            "bump PLAN_CACHE_VERSION when plan output changes"
        );
        assert_eq!(
            hash, PLAN_LAYOUT_HASH,
            "plan output changed; bump PLAN_CACHE_VERSION (now {PLAN_CACHE_VERSION}) and PLAN_LAYOUT_HASH to {hash:#x}"
        );
    }
}
