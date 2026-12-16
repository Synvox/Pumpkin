//! Siege jobs, gate close/breach, and town ownership.
//!
//! Capture is a flag-plate hold: attackers standing on the keep plinth with
//! more bodies than defenders on that plate for [`HOLD_TICKS`] flip the town.
//! A stacked attacking column is not frozen by keep guards merely nearby;
//! defenders on the plate can still contest. An empty plate decays progress.
//! Villagers reclaim the same way. Ownership is a JSON file in the world
//! folder so it survives restarts.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use pumpkin_core::world::World;
use pumpkin_data::Block;
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::world::BlockFlags;
use serde::{Deserialize, Serialize};

use crate::faction::KingdomId;
use crate::geom::{Dir, Rect};
use crate::info::GateInfo;
use std::sync::Arc;

/// Ticks raiders (or villagers) must hold the flag plate uncontested.
pub const HOLD_TICKS: u32 = 200;
/// Oak-fence mast height above the pedestal (banner sits on top).
pub const FLAG_MAST_FENCES: i32 = 8;
/// Wool panel beside the banner: 3 wide, 2 tall.
pub const FLAG_PANEL_WIDTH: i32 = 3;
pub const FLAG_PANEL_HEIGHT: i32 = 2;
/// Brazier offset from the mast (court corners of a 5×5).
pub const FLAG_BRAZIER_OFFSET: i32 = 2;
/// Standing on the 3×3 plate ring (blocks from the mast).
pub const FLAG_PLATE_RANGE: f64 = 2.25;
/// Defenders this close pause the clock without occupying the plate.
pub const FLAG_PAUSE_RANGE: f64 = 4.0;
/// Extra Y so ladder crews and archers stand on the wall walk, not the dirt.
pub const WALL_WALK_LIFT: i32 = 6;
/// Cheap place/break: skip neighbour shape, added, and drop callbacks.
/// `NOTIFY_LISTENERS` still sends the hole to clients; callers amortise those
/// writes (2 punch/repair/portcullis cells per town tick).
pub const SIEGE_PLACE_FLAGS: BlockFlags = BlockFlags::NOTIFY_LISTENERS
    .union(BlockFlags::SKIP_DROPS)
    .union(BlockFlags::SKIP_BLOCK_ADDED_CALLBACK)
    .union(BlockFlags::SKIP_BLOCK_ENTITY_REPLACED_CALLBACK)
    .union(BlockFlags::UPDATE_KNOWN_SHAPE);
/// Scan around a gate column when closing or ramming.
const GATE_SCAN: i32 = 3;
const GATE_HEIGHT: i32 = 5;

/// Who currently holds the town.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TownOwner {
    Kingdom(String),
    Pillager,
}

impl TownOwner {
    #[must_use]
    pub fn kingdom(id: &KingdomId) -> Self {
        Self::Kingdom(id.as_str().to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Kingdom(name) => name.as_str(),
            Self::Pillager => "pillager",
        }
    }

    #[must_use]
    pub fn is_pillager(&self) -> bool {
        matches!(self, Self::Pillager)
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        if raw.eq_ignore_ascii_case("pillager") {
            Self::Pillager
        } else {
            Self::Kingdom(raw.to_ascii_lowercase())
        }
    }
}

/// How a raider contributes to the siege.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarchJob {
    /// Melee shield-wall at the threatened gate.
    Assault,
    /// Sapper crew pushing the ram.
    Ram,
    Ladder,
    /// Crossbow line that holds a standoff short of the gate.
    Crossbow,
    /// Plants and detonates breach charges on walls and gates.
    Sapper,
}

impl MarchJob {
    /// Mix for one wave: a small ram crew, then ~1/3 shield, rest crossbows.
    #[must_use]
    pub fn for_wave_index(index: usize, count: usize) -> Self {
        let ram_n = ram_crew_size(count);
        if index < ram_n {
            return Self::Ram;
        }
        let sapper_n = crate::blast::sapper_count(count as u16);
        if index < ram_n + sapper_n {
            return Self::Sapper;
        }
        let rest = index - ram_n - sapper_n;
        if rest % 3 == 0 {
            Self::Assault
        } else {
            Self::Crossbow
        }
    }

    #[must_use]
    pub fn assign(index: usize, vindicator: bool) -> Self {
        if vindicator {
            Self::Ram
        } else {
            Self::for_wave_index(index, index.saturating_add(1).max(8))
        }
    }

    #[must_use]
    pub const fn tag(self) -> Option<&'static str> {
        match self {
            Self::Ram => Some(crate::faction::TAG_JOB_RAM),
            Self::Ladder => Some(crate::faction::TAG_JOB_LADDER),
            Self::Crossbow => Some(crate::faction::TAG_JOB_CROSSBOW),
            Self::Sapper => Some(crate::faction::TAG_JOB_SAPPER),
            Self::Assault => None,
        }
    }

    #[must_use]
    pub fn from_tags<'a>(tags: impl IntoIterator<Item = &'a String>) -> Self {
        let mut job = Self::Assault;
        for tag in tags {
            if tag == crate::faction::TAG_JOB_RAM {
                return Self::Ram;
            }
            if tag == crate::faction::TAG_JOB_SAPPER {
                return Self::Sapper;
            }
            if tag == crate::faction::TAG_JOB_LADDER {
                job = Self::Ladder;
            }
            if tag == crate::faction::TAG_JOB_CROSSBOW {
                job = Self::Crossbow;
            }
        }
        job
    }
}

/// Two to six sappers on a wave of 8+.
#[must_use]
pub fn ram_crew_size(count: usize) -> usize {
    if count < 8 {
        0
    } else {
        (count / 10).clamp(2, 6)
    }
}

/// File name written next to `level.dat`.
pub const OWNERSHIP_FILE: &str = "kingdoms-ownership.json";

/// Player rank from kills, captures, and defenses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Levy,
    Freeman,
    Sergeant,
    Knight,
    Banneret,
}

impl Rank {
    #[must_use]
    pub const fn from_renown(renown: u32) -> Self {
        if renown >= 100 {
            Self::Banneret
        } else if renown >= 50 {
            Self::Knight
        } else if renown >= 25 {
            Self::Sergeant
        } else if renown >= 10 {
            Self::Freeman
        } else {
            Self::Levy
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Levy => "levy",
            Self::Freeman => "freeman",
            Self::Sergeant => "sergeant",
            Self::Knight => "knight",
            Self::Banneret => "banneret",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "levy" => Some(Self::Levy),
            "freeman" => Some(Self::Freeman),
            "sergeant" => Some(Self::Sergeant),
            "knight" | "captain" => Some(Self::Knight),
            "banneret" => Some(Self::Banneret),
            _ => None,
        }
    }

    /// Three-tier enlist rank shown to players and `GET /state`.
    #[must_use]
    pub const fn enlist(self) -> EnlistRank {
        match self {
            Self::Levy | Self::Freeman => EnlistRank::Levy,
            Self::Sergeant => EnlistRank::Sergeant,
            Self::Knight | Self::Banneret => EnlistRank::Captain,
        }
    }

    /// Kills needed for [`Self::from_renown`] when captures and defenses are 0.
    #[must_use]
    pub const fn min_kills(self) -> u32 {
        match self {
            Self::Levy => 0,
            Self::Freeman => 10,
            Self::Sergeant => 25,
            Self::Knight => 50,
            Self::Banneret => 100,
        }
    }
}

/// Enlist kit and rally cap: levy, then sergeant, then captain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EnlistRank {
    Levy,
    Sergeant,
    Captain,
}

impl EnlistRank {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Levy => "levy",
            Self::Sergeant => "sergeant",
            Self::Captain => "captain",
        }
    }

    /// Nearby soldiers a player of this rank can lead. Levy cannot rally.
    #[must_use]
    pub const fn rally_cap(self) -> u32 {
        match self {
            Self::Levy => 0,
            Self::Sergeant => 12,
            Self::Captain => 24,
        }
    }

    #[must_use]
    pub const fn kit_name(self) -> &'static str {
        self.as_str()
    }
}

/// Persisted war record for one player.
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlayerStats {
    #[serde(default)]
    pub kills: u32,
    #[serde(default)]
    pub captures: u32,
    #[serde(default)]
    pub defenses: u32,
    #[serde(default)]
    pub bounties: u32,
    #[serde(default)]
    pub banner_given: bool,
}

impl PlayerStats {
    #[must_use]
    pub fn renown(&self) -> u32 {
        self.kills
            .saturating_add(self.captures.saturating_mul(5))
            .saturating_add(self.defenses.saturating_mul(3))
            .saturating_add(self.bounties.saturating_mul(crate::bounty::BOUNTY_RENOWN))
    }

    #[must_use]
    pub fn rank(&self) -> Rank {
        Rank::from_renown(self.renown())
    }
}

#[derive(Default, Serialize, Deserialize)]
struct OwnershipFile {
    towns: HashMap<String, String>,
    #[serde(default)]
    players: HashMap<String, String>,
    #[serde(default)]
    scores: HashMap<String, i32>,
    #[serde(default)]
    clock_tick: u32,
    #[serde(default)]
    next_raid_id: u32,
    #[serde(default)]
    last_clock_tick: u32,
    #[serde(default)]
    damage: HashMap<String, String>,
    #[serde(default)]
    stats: HashMap<String, PlayerStats>,
    #[serde(default)]
    wars: HashMap<String, SavedTown>,
}

/// World-folder path for the ownership file.
#[must_use]
pub fn ownership_path(world_root: &Path) -> PathBuf {
    world_root.join(OWNERSHIP_FILE)
}

/// One virtual soldier persisted across a restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedGhost {
    #[serde(default)]
    pub faction: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    #[serde(default)]
    pub bearer: bool,
    #[serde(default)]
    pub raider: bool,
    #[serde(default)]
    pub job: String,
    #[serde(default)]
    pub role: String,
}

/// Active raid snapshot. Living entity ids are discarded; bodies become ghosts.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedRaid {
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub side: String,
    #[serde(default)]
    pub raiders: u16,
    #[serde(default)]
    pub extra_defenders: u16,
    #[serde(default)]
    pub waves: u8,
    #[serde(default)]
    pub wave: u8,
    #[serde(default)]
    pub spawned_this_wave: u16,
    #[serde(default)]
    pub last_wave_tick: u32,
    #[serde(default)]
    pub camp_x: i32,
    #[serde(default)]
    pub camp_z: i32,
    #[serde(default)]
    pub pending_left: u16,
    #[serde(default)]
    pub pending_retake: u16,
    #[serde(default)]
    pub extra_left: u16,
    #[serde(default)]
    pub materialized: bool,
    #[serde(default)]
    pub virt_raiders: u16,
    #[serde(default)]
    pub virt_defenders: u16,
    #[serde(default)]
    pub virt_march: u32,
    #[serde(default)]
    pub ghosts: Vec<SavedGhost>,
}

/// Per-town war clock, repair window, and raid that must survive a restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedTown {
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub occupy_hold: u32,
    #[serde(default)]
    pub retake_hold: u32,
    #[serde(default)]
    pub hold_lockout: u32,
    #[serde(default)]
    pub repair_until: u32,
    #[serde(default)]
    pub repair_started: u32,
    #[serde(default)]
    pub repair_placed: u32,
    #[serde(default)]
    pub gate_breached: bool,
    #[serde(default)]
    pub alarm: bool,
    #[serde(default)]
    pub repair_jobs: Vec<crate::repair::RepairJob>,
    #[serde(default)]
    pub repair_restored: Vec<(i32, i32, i32)>,
    #[serde(default)]
    pub raid: Option<SavedRaid>,
}

/// Loaded towns, player membership, scores, and war clock.
#[derive(Default, Clone)]
pub struct SavedState {
    pub towns: HashMap<String, TownOwner>,
    pub players: HashMap<String, String>,
    pub scores: HashMap<String, i32>,
    pub clock_tick: u32,
    pub next_raid_id: u32,
    pub last_clock_tick: u32,
    pub damage: HashMap<String, crate::damage::DamageState>,
    pub stats: HashMap<String, PlayerStats>,
    pub wars: HashMap<String, SavedTown>,
}

/// Load town id → owner from `kingdoms-ownership.json`.
#[must_use]
pub fn load_ownership(path: &Path) -> HashMap<String, TownOwner> {
    load_state(path).towns
}

/// Load towns, players, scores, and the war clock from `kingdoms-ownership.json`.
#[must_use]
pub fn load_state(path: &Path) -> SavedState {
    let Ok(bytes) = std::fs::read_to_string(path) else {
        return SavedState::default();
    };
    let Ok(file) = serde_json::from_str::<OwnershipFile>(&bytes) else {
        tracing::warn!(?path, "kingdoms ownership file unreadable");
        return SavedState::default();
    };
    SavedState {
        towns: file
            .towns
            .into_iter()
            .map(|(id, owner)| (id, TownOwner::parse(&owner)))
            .collect(),
        players: file.players,
        scores: file.scores,
        clock_tick: file.clock_tick,
        next_raid_id: file.next_raid_id,
        last_clock_tick: file.last_clock_tick,
        damage: file
            .damage
            .into_iter()
            .map(|(id, raw)| (id, crate::damage::DamageState::parse(&raw)))
            .collect(),
        stats: file.stats,
        wars: file.wars,
    }
}

/// Disk wars for towns that are not live. A second `attach_world` must not
/// overlay a stale snapshot onto a town that already has a repair queue.
#[allow(clippy::implicit_hasher)]
pub fn merge_pending_wars(
    live: &HashSet<String>,
    disk: HashMap<String, SavedTown>,
    pending: &mut HashMap<String, SavedTown>,
) {
    for (id, saved) in disk {
        if live.contains(&id) {
            continue;
        }
        pending.entry(id).or_insert(saved);
    }
}

/// Persist town ownership. Overwrites the file.
#[allow(clippy::implicit_hasher)]
pub fn save_ownership(path: &Path, owners: &HashMap<String, TownOwner>) -> std::io::Result<()> {
    save_state(
        path,
        &SavedState {
            towns: owners.clone(),
            ..SavedState::default()
        },
    )
}

/// Persist towns, players, scores, and the war clock. Overwrites the file.
pub fn save_state(path: &Path, state: &SavedState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OwnershipFile {
        towns: state
            .towns
            .iter()
            .map(|(id, owner)| (id.clone(), owner.as_str().to_owned()))
            .collect(),
        players: state.players.clone(),
        scores: state.scores.clone(),
        clock_tick: state.clock_tick,
        next_raid_id: state.next_raid_id,
        last_clock_tick: state.last_clock_tick,
        damage: state
            .damage
            .iter()
            .map(|(id, state)| (id.clone(), state.as_str().to_owned()))
            .collect(),
        stats: state.stats.clone(),
        wars: state.wars.clone(),
    };
    let json = serde_json::to_string_pretty(&file).unwrap_or_else(|_| "{}".to_owned());
    std::fs::write(path, json)
}

/// Write ownership off the director tick when a Tokio runtime is running.
pub fn save_state_async(path: PathBuf, state: SavedState) {
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::spawn(async move {
            match tokio::task::spawn_blocking(move || save_state(&path, &state)).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => tracing::warn!(%err, "failed to persist kingdoms ownership"),
                Err(err) => tracing::warn!(%err, "failed to persist kingdoms ownership"),
            }
        });
        return;
    }
    if let Err(err) = save_state(&path, &state) {
        tracing::warn!(%err, "failed to persist kingdoms ownership");
    }
}

/// Attackers needed on the plate: at least 3, or 5% of the surviving force.
#[must_use]
pub const fn capture_need(surviving: u32) -> u32 {
    let pct = surviving.div_ceil(20);
    if pct < 3 { 3 } else { pct }
}

/// Hold length. `KINGDOMS_HOLD_TICKS` overrides [`HOLD_TICKS`] when set and > 0.
#[must_use]
pub fn hold_ticks() -> u32 {
    std::env::var("KINGDOMS_HOLD_TICKS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(HOLD_TICKS)
}

/// Who is standing on the plate versus merely nearby.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlagPresence {
    pub attackers_on_plate: u32,
    pub defenders_on_plate: u32,
    pub attackers_near: u32,
    pub defenders_near: u32,
}

impl FlagPresence {
    /// Treat both sides as on-plate counts (abstract fronts, simple tests).
    #[must_use]
    pub const fn stacked(attackers: u32, defenders: u32) -> Self {
        Self {
            attackers_on_plate: attackers,
            defenders_on_plate: defenders,
            attackers_near: attackers,
            defenders_near: defenders,
        }
    }
}

/// Horizontal distance from the mast column centre.
#[must_use]
pub fn flag_dist(flag: (i32, i32), x: f64, z: f64) -> f64 {
    (x - f64::from(flag.0) - 0.5).hypot(z - f64::from(flag.1) - 0.5)
}

/// Standing on the pressure-plate ring.
#[must_use]
pub fn on_flag_plate(flag: (i32, i32), x: f64, z: f64) -> bool {
    flag_dist(flag, x, z) <= FLAG_PLATE_RANGE
}

/// Close enough to pause a capture (includes the plate).
#[must_use]
pub fn near_flag(flag: (i32, i32), x: f64, z: f64) -> bool {
    flag_dist(flag, x, z) <= FLAG_PAUSE_RANGE
}

/// The 3×3 plinth, mast, plates, wool panel, and brazier columns.
#[must_use]
pub fn is_flag_column(flag: (i32, i32), x: i32, z: i32) -> bool {
    (x - flag.0).abs() <= FLAG_BRAZIER_OFFSET && (z - flag.1).abs() <= FLAG_BRAZIER_OFFSET
}

/// Banner colour for the current owner.
#[must_use]
pub fn owner_banner(owner: &TownOwner) -> &'static Block {
    match owner {
        TownOwner::Kingdom(name) if name == "raven" => &Block::BLUE_BANNER,
        TownOwner::Pillager => &Block::BLACK_BANNER,
        TownOwner::Kingdom(_) => &Block::GREEN_BANNER,
    }
}

/// Wool panel colour for the current owner (readable at a distance).
#[must_use]
pub fn owner_wool(owner: &TownOwner) -> &'static Block {
    match owner {
        TownOwner::Kingdom(name) if name == "raven" => &Block::BLUE_WOOL,
        TownOwner::Pillager => &Block::BLACK_WOOL,
        TownOwner::Kingdom(_) => &Block::GREEN_WOOL,
    }
}

/// Advance a courtyard hold. Returns the new hold counter and a flip, if any.
///
/// Attackers must meet [`capture_need`] on the plate with more holders than
/// defenders standing on it.
#[must_use]
pub fn tick_hold(
    current: &TownOwner,
    raiders_in_keep: u32,
    defenders_in_keep: u32,
    occupy_hold: u32,
    retake_hold: u32,
    occupy_need: u32,
    retake_need: u32,
) -> HoldUpdate {
    tick_hold_n(
        current,
        raiders_in_keep,
        defenders_in_keep,
        occupy_hold,
        retake_hold,
        occupy_need,
        retake_need,
        1,
    )
}

/// Same as [`tick_hold`], adding `delta` ticks (abstract fronts step in batches).
#[must_use]
pub fn tick_hold_n(
    current: &TownOwner,
    raiders_in_keep: u32,
    defenders_in_keep: u32,
    occupy_hold: u32,
    retake_hold: u32,
    occupy_need: u32,
    retake_need: u32,
    delta: u32,
) -> HoldUpdate {
    tick_flag_hold(
        current,
        FlagPresence::stacked(raiders_in_keep, defenders_in_keep),
        occupy_hold,
        retake_hold,
        occupy_need,
        retake_need,
        delta,
    )
}

/// Plate-aware hold: a stacked column captures unless defenders match it
/// on the plate. Nearby keep guards do not freeze the clock.
#[must_use]
pub fn tick_flag_hold(
    current: &TownOwner,
    presence: FlagPresence,
    occupy_hold: u32,
    retake_hold: u32,
    occupy_need: u32,
    retake_need: u32,
    delta: u32,
) -> HoldUpdate {
    let mut occupy = occupy_hold;
    let mut retake = retake_hold;
    let hold = hold_ticks();
    let occupy_ok = presence.attackers_on_plate >= 1
        && presence.attackers_near >= occupy_need
        && presence.attackers_on_plate > presence.defenders_on_plate;
    let retake_ok = presence.defenders_on_plate >= retake_need
        && presence.defenders_on_plate > presence.attackers_on_plate;
    let contested = presence.attackers_on_plate > 0 && presence.defenders_on_plate > 0;
    if occupy_ok {
        occupy = occupy.saturating_add(delta);
        retake = 0;
        // Kingdom armies (and pillagers) both flip a town by holding the flag.
        // Skipping pillager-owned towns here left abstract KvK / retake fronts
        // stuck at occupy_hold >> HOLD_TICKS.
        if occupy >= hold {
            return HoldUpdate {
                occupy_hold: 0,
                retake_hold: 0,
                captured: true,
                retaken: false,
                paused: false,
            };
        }
        return HoldUpdate {
            occupy_hold: occupy,
            retake_hold: retake,
            captured: false,
            retaken: false,
            paused: false,
        };
    }
    if retake_ok {
        occupy = 0;
        if current.is_pillager() {
            retake = retake.saturating_add(delta);
            if retake >= hold {
                return HoldUpdate {
                    occupy_hold: 0,
                    retake_hold: 0,
                    captured: false,
                    retaken: true,
                    paused: false,
                };
            }
        } else {
            // Already own the town. Holding the plate clears occupy;
            // do not grow retake_hold (that meter used to run past HOLD_TICKS).
            retake = 0;
        }
        return HoldUpdate {
            occupy_hold: occupy,
            retake_hold: retake,
            captured: false,
            retaken: false,
            paused: false,
        };
    }
    if contested {
        return HoldUpdate {
            occupy_hold: occupy,
            retake_hold: retake,
            captured: false,
            retaken: false,
            paused: true,
        };
    }
    occupy = occupy.saturating_sub(delta);
    retake = retake.saturating_sub(delta);
    HoldUpdate {
        occupy_hold: occupy,
        retake_hold: retake,
        captured: false,
        retaken: false,
        paused: false,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoldUpdate {
    pub occupy_hold: u32,
    pub retake_hold: u32,
    pub captured: bool,
    pub retaken: bool,
    pub paused: bool,
}

/// Close the portcullis: fill air in each gate opening with iron bars.
pub fn close_gates(world: &Arc<World>, gates: &[GateInfo], floor_y: impl Fn(i32, i32) -> i32) {
    for pos in portcullis_cells(world, gates, floor_y) {
        let _ = place_portcullis_bar(world, pos);
    }
    for gate in gates {
        tracing::info!("kingdoms gate closed x={} z={}", gate.x, gate.z);
    }
}

/// Air cells in each gate opening, for amortised portcullis writes.
#[must_use]
pub fn portcullis_cells(
    world: &World,
    gates: &[GateInfo],
    floor_y: impl Fn(i32, i32) -> i32,
) -> Vec<BlockPos> {
    let mut out = Vec::new();
    for gate in gates {
        let y0 = floor_y(gate.x, gate.z);
        for pos in gate_cells(gate, y0) {
            if !world.is_loaded(&pos) {
                continue;
            }
            let (block, _) = world.get_block_and_state(&pos);
            if block.id == Block::AIR.id {
                out.push(pos);
            }
        }
    }
    out
}

/// Place one iron-bar portcullis cell. Returns whether the world changed.
pub fn place_portcullis_bar(world: &Arc<World>, pos: BlockPos) -> bool {
    let (block, _) = world.get_block_and_state(&pos);
    if block.id != Block::AIR.id {
        return false;
    }
    world.set_block_state(&pos, Block::IRON_BARS.default_state.id, SIEGE_PLACE_FLAGS);
    true
}

/// Iron-bar cells in a gate opening, for amortised ram writes.
#[must_use]
pub fn gate_bar_cells(world: &World, gate: GateInfo, floor_y: i32) -> Vec<BlockPos> {
    let mut out = Vec::new();
    for pos in gate_cells(&gate, floor_y) {
        if !world.is_loaded(&pos) {
            continue;
        }
        let (block, _) = world.get_block_and_state(&pos);
        if block.id == Block::IRON_BARS.id {
            out.push(pos);
        }
    }
    out
}

/// Clear one iron-bar portcullis cell. Returns whether the world changed.
pub fn clear_gate_bar(world: &Arc<World>, pos: BlockPos) -> bool {
    let (block, _) = world.get_block_and_state(&pos);
    if block.id != Block::IRON_BARS.id {
        return false;
    }
    world.set_block_state(&pos, Block::AIR.default_state.id, SIEGE_PLACE_FLAGS);
    true
}

/// Ram a threatened gate: iron bars become air so the courtyard is open.
pub fn breach_gate(world: &Arc<World>, gate: GateInfo, floor_y: i32) -> u32 {
    let cells = gate_bar_cells(world, gate, floor_y);
    let mut cleared = 0u32;
    for pos in cells {
        if clear_gate_bar(world, pos) {
            cleared += 1;
        }
    }
    if cleared > 0 {
        tracing::info!(
            "kingdoms ram breached the gate x={} z={} cleared={cleared}",
            gate.x,
            gate.z
        );
    }
    cleared
}

fn gate_cells(gate: &GateInfo, floor_y: i32) -> Vec<BlockPos> {
    let mut out = Vec::new();
    let (dx, dz) = match gate.facing {
        Dir::North | Dir::South => (GATE_SCAN, 1),
        Dir::East | Dir::West => (1, GATE_SCAN),
    };
    for y in floor_y + 1..=floor_y + GATE_HEIGHT {
        for x in gate.x - dx..=gate.x + dx {
            for z in gate.z - dz..=gate.z + dz {
                out.push(BlockPos::new(x, y, z));
            }
        }
    }
    out
}

/// True when `(x, z)` is inside the keep courtyard (inner bailey).
#[must_use]
pub fn in_courtyard(rect: Rect, x: f64, z: f64) -> bool {
    let ix = x.floor() as i32;
    let iz = z.floor() as i32;
    ix >= rect.min_x && ix <= rect.max_x && iz >= rect.min_z && iz <= rect.max_z
}

/// Inner bailey minus the gatehouse. `castle.inner` includes the portcullis,
/// so a wave at the gate must not count as occupying the keep.
#[must_use]
pub fn in_capture_zone(inner: Rect, gatehouse: Rect, x: f64, z: f64) -> bool {
    in_courtyard(inner, x, z) && !in_courtyard(gatehouse, x, z)
}

/// One column to try as a respawn stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandCandidate {
    pub x: i32,
    pub z: i32,
}

/// Standable column: solid underfoot, two air blocks for the player.
#[must_use]
pub fn column_is_standable(
    x: i32,
    z: i32,
    floor_y: i32,
    solid: impl Fn(i32, i32, i32) -> bool,
) -> bool {
    let feet = floor_y;
    solid(x, feet - 1, z) && !solid(x, feet, z) && !solid(x, feet + 1, z)
}

/// Pick a standable keep courtyard column, then the nearest friendly fallback.
/// Always returns a column: last resort is the keep itself at `floor_y`.
#[must_use]
pub fn pick_safe_stand(
    keep: StandCandidate,
    courtyard: Rect,
    fallbacks: &[StandCandidate],
    floor_y: impl Fn(i32, i32) -> i32,
    solid: impl Fn(i32, i32, i32) -> bool,
) -> (i32, i32, i32) {
    let mut candidates = Vec::new();
    let min_x = courtyard.min_x.min(keep.x - 8);
    let max_x = courtyard.max_x.max(keep.x + 8);
    let min_z = courtyard.min_z.min(keep.z - 8);
    let max_z = courtyard.max_z.max(keep.z + 8);
    for radius in 1i32..=12 {
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                if dx.abs() != radius && dz.abs() != radius {
                    continue;
                }
                let x = keep.x + dx;
                let z = keep.z + dz;
                if x < min_x || x > max_x || z < min_z || z > max_z {
                    continue;
                }
                candidates.push(StandCandidate { x, z });
            }
        }
    }
    candidates.extend(fallbacks.iter().copied());
    let mut court_best: Option<(i32, i32, i32)> = None;
    let mut other_best: Option<(i32, i32, i32)> = None;
    for c in candidates {
        if courtyard.contains(c.x, c.z) && on_courtyard_edge(courtyard, c.x, c.z) {
            continue;
        }
        let y = floor_y(c.x, c.z);
        if !column_is_standable(c.x, c.z, y, &solid) {
            continue;
        }
        let slot = if courtyard.contains(c.x, c.z) {
            &mut court_best
        } else {
            &mut other_best
        };
        match *slot {
            None => *slot = Some((c.x, y, c.z)),
            Some((_, by, _)) if y < by => *slot = Some((c.x, y, c.z)),
            _ => {}
        }
    }
    if let Some(stand) = court_best.or(other_best) {
        return stand;
    }
    if let Some(c) = fallbacks.first() {
        return (c.x, floor_y(c.x, c.z), c.z);
    }
    let y = floor_y(keep.x, keep.z);
    (keep.x, y, keep.z)
}

fn on_courtyard_edge(rect: Rect, x: i32, z: i32) -> bool {
    x == rect.min_x || x == rect.max_x || z == rect.min_z || z == rect.max_z
}

/// Lowest open bailey column around the keep, using plan occupancy.
///
/// Inner-ward terraces sit next to the keep at roof height; the real court is
/// the lower grass. Prefer that Y, then the nearest column at that floor.
#[must_use]
pub fn pick_open_court(
    keep: StandCandidate,
    is_open: impl Fn(i32, i32) -> bool,
    floor_y: impl Fn(i32, i32) -> i32,
    radius: i32,
) -> Option<(i32, i32, i32)> {
    let mut best = None;
    let mut best_key = (i32::MAX, i32::MAX);
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            if dx.abs() < 4 && dz.abs() < 4 {
                continue;
            }
            let x = keep.x + dx;
            let z = keep.z + dz;
            if !is_open(x, z) {
                continue;
            }
            let y = floor_y(x, z);
            let d = dx.abs() + dz.abs();
            let key = (y, d);
            if key < best_key {
                best_key = key;
                best = Some((x, y, z));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ownership_round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("kingdoms-own-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = ownership_path(&dir);
        let mut owners = HashMap::new();
        owners.insert("20261025:0:0".to_owned(), TownOwner::Pillager);
        owners.insert(
            "20261025:1:0".to_owned(),
            TownOwner::Kingdom("alder".to_owned()),
        );
        save_ownership(&path, &owners).unwrap();
        let back = load_ownership(&path);
        assert_eq!(back.get("20261025:0:0"), Some(&TownOwner::Pillager));
        assert_eq!(
            back.get("20261025:1:0"),
            Some(&TownOwner::Kingdom("alder".to_owned()))
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn scores_and_clock_survive_a_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("kingdoms-war-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = ownership_path(&dir);
        let mut towns = HashMap::new();
        towns.insert("20261025:0:0".to_owned(), TownOwner::Pillager);
        let mut scores = HashMap::new();
        scores.insert("pillager".to_owned(), 3);
        scores.insert("alder".to_owned(), 1);
        save_state(
            &path,
            &SavedState {
                towns,
                players: HashMap::new(),
                scores,
                clock_tick: 4800,
                next_raid_id: 7,
                last_clock_tick: 2400,
                damage: HashMap::new(),
                stats: HashMap::new(),
                wars: HashMap::new(),
            },
        )
        .unwrap();
        let back = load_state(&path);
        assert_eq!(back.towns.get("20261025:0:0"), Some(&TownOwner::Pillager));
        assert_eq!(back.scores.get("pillager"), Some(&3));
        assert_eq!(back.clock_tick, 4800);
        assert_eq!(back.next_raid_id, 7);
        assert_eq!(back.last_clock_tick, 2400);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn keep_respawn_skips_a_walled_column_and_uses_the_courtyard() {
        let keep = StandCandidate { x: 10, z: 10 };
        let court = Rect::new(8, 8, 14, 14);
        let solid = |x: i32, y: i32, z: i32| {
            if x == 10 && z == 10 {
                return (79..=82).contains(&y);
            }
            y == 79
        };
        let floor = |_x: i32, _z: i32| 80;
        let (x, y, z) = pick_safe_stand(keep, court, &[], floor, solid);
        assert_ne!((x, z), (10, 10), "walled keep column must not be chosen");
        assert!(column_is_standable(x, z, y, solid));
        assert_eq!(y, 80);
        // Keep roof is standable too; courtyard still wins.
        let roof_ok = |x: i32, y: i32, _z: i32| y == 79 || (x == 10 && y == 174);
        let roof_y = |x: i32, _z: i32| if x == 10 { 175 } else { 80 };
        let (x, y, z) = pick_safe_stand(keep, court, &[], roof_y, roof_ok);
        assert_ne!((x, z), (10, 10), "keep roof must not beat the courtyard");
        assert_eq!(y, 80);
    }

    #[test]
    fn keep_respawn_skips_the_curtain_ring() {
        let keep = StandCandidate { x: 10, z: 10 };
        let court = Rect::new(4, 4, 16, 16);
        let solid = |x: i32, y: i32, z: i32| {
            let wall = x == 4 || x == 16 || z == 4 || z == 16;
            if wall {
                return (79..=85).contains(&y);
            }
            y == 79
        };
        let floor = |x: i32, z: i32| {
            if x == 4 || x == 16 || z == 4 || z == 16 {
                86
            } else {
                80
            }
        };
        let (x, y, z) = pick_safe_stand(keep, court, &[], floor, solid);
        assert_ne!(x, 4);
        assert_ne!(x, 16);
        assert_ne!(z, 4);
        assert_ne!(z, 16);
        assert!(court.contains(x, z));
        assert!(column_is_standable(x, z, y, solid));
        assert_eq!(y, 80);
    }

    #[test]
    fn keep_respawn_prefers_courtyard_over_world_spawn() {
        let keep = StandCandidate { x: 100, z: 100 };
        let court = Rect::new(90, 90, 110, 110);
        let spawn = StandCandidate { x: 0, z: 0 };
        let solid = |_x: i32, y: i32, _z: i32| y == 79 || y == 63;
        let floor = |x: i32, z: i32| {
            if x == 0 && z == 0 { 64 } else { 80 }
        };
        let (x, y, z) = pick_safe_stand(keep, court, &[spawn], floor, solid);
        assert!(
            court.contains(x, z),
            "respawn {x},{y},{z} must stay in the court"
        );
        assert_ne!((x, z), (0, 0));
        assert_eq!(y, 80);
        assert!(column_is_standable(x, z, y, solid));
    }

    #[test]
    fn pick_open_court_skips_the_keep_mass() {
        let keep = StandCandidate { x: 10, z: 10 };
        let is_open = |x: i32, z: i32| (x - 10).abs() >= 6 || (z - 10).abs() >= 6;
        let floor = |_x: i32, _z: i32| 80;
        let (x, y, z) = pick_open_court(keep, is_open, floor, 12).expect("open bailey");
        assert!((x - 10).abs() >= 6 || (z - 10).abs() >= 6);
        assert_ne!((x, z), (10, 10));
        assert_eq!(y, 80);
    }

    #[test]
    fn pick_open_court_prefers_the_lower_bailey_over_the_keep_terrace() {
        let keep = StandCandidate { x: 10, z: 10 };
        let is_open = |_x: i32, _z: i32| true;
        let floor = |x: i32, z: i32| {
            if (x - 10).abs() <= 12 && (z - 10).abs() <= 12 {
                173
            } else {
                80
            }
        };
        let (x, y, z) = pick_open_court(keep, is_open, floor, 20).expect("lower bailey");
        assert_eq!(y, 80, "respawn {x},{y},{z} must not stay on the keep roof");
        assert!((x - 10).abs() > 12 || (z - 10).abs() > 12);
        assert_ne!((x, z), (10, 10));
    }

    #[test]
    fn keep_respawn_picks_the_lower_courtyard_over_the_keep_roof() {
        let keep = StandCandidate { x: 10, z: 10 };
        let court = Rect::new(0, 0, 20, 20);
        let solid = |x: i32, y: i32, z: i32| {
            if x == 10 && z == 10 {
                return y <= 173;
            }
            y == 79
        };
        let floor = |x: i32, z: i32| {
            if x == 10 && z == 10 { 174 } else { 80 }
        };
        let (x, y, z) = pick_safe_stand(keep, court, &[], floor, solid);
        assert_ne!((x, z), (10, 10));
        assert_eq!(y, 80);
        assert!(court.contains(x, z));
    }

    #[test]
    fn keep_respawn_falls_back_to_the_nearest_friendly_town() {
        let keep = StandCandidate { x: 0, z: 0 };
        let court = Rect::new(0, 0, 0, 0);
        let other = StandCandidate { x: 40, z: 2 };
        let solid = |x: i32, y: i32, _z: i32| {
            if x == 40 {
                return y == 63;
            }
            true
        };
        let floor = |x: i32, _z: i32| if x == 40 { 64 } else { 80 };
        let (x, y, z) = pick_safe_stand(keep, court, &[other], floor, solid);
        assert_eq!((x, y, z), (40, 64, 2));
    }

    #[test]
    fn capture_zone_excludes_the_gatehouse() {
        let inner = crate::geom::Rect::new(0, 0, 40, 40);
        let gatehouse = crate::geom::Rect::new(16, 0, 24, 8);
        assert!(in_capture_zone(inner, gatehouse, 20.5, 22.5));
        assert!(in_capture_zone(inner, gatehouse, 20.5, 40.5));
        assert!(!in_capture_zone(inner, gatehouse, 20.5, 4.5));
        assert!(!in_capture_zone(inner, gatehouse, 20.5, 0.5));
        assert!(!in_capture_zone(inner, gatehouse, 100.0, 100.0));
        assert!(!in_capture_zone(inner, gatehouse, 20.5, 41.5));
    }

    #[test]
    fn capture_need_is_max_of_three_and_five_percent() {
        assert_eq!(capture_need(0), 3);
        assert_eq!(capture_need(50), 3);
        assert_eq!(capture_need(60), 3);
        assert_eq!(capture_need(80), 4);
        assert_eq!(capture_need(400), 20);
    }

    #[test]
    fn four_raiders_do_not_flip_a_town() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let need = capture_need(400);
        let mut hold = 0;
        let mut update = HoldUpdate::default();
        for _ in 0..HOLD_TICKS {
            update = tick_hold(&owner, 4, 0, hold, 0, need, 8);
            hold = update.occupy_hold;
        }
        assert!(!update.captured);
        assert_eq!(update.occupy_hold, 0);
    }

    #[test]
    fn capture_needs_raiders_in_the_keep_and_no_defenders() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let need = capture_need(80);
        let mut hold = 0;
        let mut update = tick_hold(&owner, 2, 0, hold, 0, need, 8);
        assert!(!update.captured);
        hold = update.occupy_hold;
        for _ in 0..HOLD_TICKS {
            update = tick_hold(&owner, need, 0, hold, 0, need, 8);
            hold = update.occupy_hold;
        }
        assert!(update.captured);
        assert_eq!(update.occupy_hold, 0);
    }

    #[test]
    fn one_holder_on_the_plate_with_enough_nearby_captures() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let update = tick_flag_hold(
            &owner,
            FlagPresence {
                attackers_on_plate: 1,
                defenders_on_plate: 0,
                attackers_near: 6,
                defenders_near: 6,
            },
            HOLD_TICKS - 1,
            0,
            6,
            3,
            1,
        );
        assert!(update.captured);
        assert!(!update.paused);
    }

    #[test]
    fn defenders_near_the_flag_do_not_pause_a_stacked_column() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let update = tick_flag_hold(
            &owner,
            FlagPresence {
                attackers_on_plate: 40,
                defenders_on_plate: 0,
                attackers_near: 40,
                defenders_near: 8,
            },
            HOLD_TICKS - 1,
            0,
            3,
            3,
            1,
        );
        assert!(update.captured);
        assert!(!update.paused);
        assert_eq!(update.occupy_hold, 0);
    }

    #[test]
    fn equal_stacks_on_the_plate_pause_capture() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let update = tick_flag_hold(
            &owner,
            FlagPresence {
                attackers_on_plate: 40,
                defenders_on_plate: 40,
                attackers_near: 40,
                defenders_near: 40,
            },
            HOLD_TICKS - 1,
            0,
            3,
            3,
            1,
        );
        assert!(!update.captured);
        assert!(update.paused);
        assert_eq!(update.occupy_hold, HOLD_TICKS - 1);
    }

    #[test]
    fn hidden_defender_outside_the_radius_does_not_block() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let mut hold = 0;
        let mut update = HoldUpdate::default();
        for _ in 0..HOLD_TICKS {
            update = tick_flag_hold(
                &owner,
                FlagPresence {
                    attackers_on_plate: 3,
                    defenders_on_plate: 0,
                    attackers_near: 3,
                    defenders_near: 0,
                },
                hold,
                0,
                3,
                3,
                1,
            );
            hold = update.occupy_hold;
        }
        assert!(update.captured);
        let flag = (10, 10);
        assert!(on_flag_plate(flag, 10.5, 10.5));
        assert!(on_flag_plate(flag, 11.5, 11.5));
        assert!(!on_flag_plate(flag, 14.5, 10.5));
        assert!(near_flag(flag, 13.5, 10.5));
        assert!(!near_flag(flag, 16.5, 10.5));
        assert!(is_flag_column(flag, 11, 11));
        assert!(is_flag_column(flag, 12, 12));
        assert!(!is_flag_column(flag, 13, 10));
        assert_eq!(FLAG_MAST_FENCES, 8);
        assert_eq!(FLAG_PANEL_WIDTH, 3);
        assert_eq!(FLAG_PANEL_HEIGHT, 2);
        assert_eq!(owner_wool(&TownOwner::Pillager).id, Block::BLACK_WOOL.id);
    }

    #[test]
    fn empty_plate_decays_progress() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let update = tick_flag_hold(&owner, FlagPresence::default(), 40, 0, 3, 3, 1);
        assert!(!update.captured);
        assert!(!update.paused);
        assert_eq!(update.occupy_hold, 39);
    }

    #[test]
    fn completion_flips_ownership_counters() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let update = tick_flag_hold(
            &owner,
            FlagPresence::stacked(3, 0),
            HOLD_TICKS - 1,
            0,
            3,
            3,
            1,
        );
        assert!(update.captured);
        assert_eq!(update.occupy_hold, 0);
        assert_eq!(owner_banner(&owner).id, Block::GREEN_BANNER.id);
        assert_eq!(
            owner_banner(&TownOwner::kingdom(&crate::faction::KingdomId::new(
                "raven"
            )))
            .id,
            Block::BLUE_BANNER.id
        );
        assert_eq!(
            owner_banner(&TownOwner::Pillager).id,
            Block::BLACK_BANNER.id
        );
    }

    #[test]
    fn villagers_retake_a_pillager_town() {
        let owner = TownOwner::Pillager;
        let mut hold = 0;
        let mut update = HoldUpdate::default();
        for _ in 0..HOLD_TICKS {
            update = tick_hold(&owner, 0, 8, 0, hold, 8, 8);
            hold = update.retake_hold;
        }
        assert!(update.retaken);
        assert!(!update.captured);
    }

    #[test]
    fn kingdom_holding_its_own_plate_does_not_grow_retake() {
        let owner = TownOwner::Kingdom("alder".to_owned());
        let mut hold = 0;
        let mut update;
        for _ in 0..(HOLD_TICKS * 10) {
            update = tick_flag_hold(
                &owner,
                FlagPresence {
                    attackers_on_plate: 0,
                    defenders_on_plate: 8,
                    attackers_near: 0,
                    defenders_near: 8,
                },
                40,
                hold,
                3,
                3,
                1,
            );
            hold = update.retake_hold;
            assert!(
                !update.retaken,
                "a kingdom-owned town is already held; retake must not flip"
            );
            assert_eq!(
                update.occupy_hold, 0,
                "defenders on their own plate clear occupy"
            );
            assert!(
                update.retake_hold == 0,
                "retake_hold must reset, not run past HOLD_TICKS (got {})",
                update.retake_hold
            );
        }
        assert_eq!(hold, 0);
        let capped = tick_flag_hold(
            &owner,
            FlagPresence {
                attackers_on_plate: 0,
                defenders_on_plate: 8,
                attackers_near: 0,
                defenders_near: 8,
            },
            0,
            HOLD_TICKS.saturating_mul(8),
            3,
            3,
            1,
        );
        assert_eq!(capped.retake_hold, 0);
        assert!(!capped.retaken);
    }

    #[test]
    fn kingdom_army_can_occupy_a_pillager_town() {
        let owner = TownOwner::Pillager;
        let mut hold = 0;
        let mut update = HoldUpdate::default();
        for _ in 0..HOLD_TICKS {
            update = tick_hold(&owner, 8, 0, hold, 0, 8, 8);
            hold = update.occupy_hold;
        }
        assert!(update.captured);
        assert!(!update.retaken);
    }

    #[test]
    fn ram_crew_are_every_eighth_plus_vindicators() {
        assert_eq!(MarchJob::for_wave_index(0, 12), MarchJob::Ram);
        assert_eq!(MarchJob::for_wave_index(1, 12), MarchJob::Ram);
        assert_eq!(MarchJob::for_wave_index(2, 12), MarchJob::Assault);
        assert_eq!(MarchJob::for_wave_index(3, 12), MarchJob::Crossbow);
        assert_eq!(MarchJob::assign(3, true), MarchJob::Ram);
        assert_eq!(ram_crew_size(12), 2);
        assert_eq!(ram_crew_size(4), 0);
        assert_eq!(MarchJob::for_wave_index(4, 40), MarchJob::Sapper);
        assert_eq!(MarchJob::for_wave_index(5, 40), MarchJob::Sapper);
    }

    #[test]
    fn renown_ranks_from_kills_captures_and_defenses() {
        let levy = PlayerStats::default();
        assert_eq!(levy.renown(), 0);
        assert_eq!(levy.rank(), Rank::Levy);
        assert_eq!(Rank::parse("Freeman"), Some(Rank::Freeman));
        assert_eq!(Rank::parse("captain"), Some(Rank::Knight));
        assert_eq!(Rank::Levy.enlist(), EnlistRank::Levy);
        assert_eq!(Rank::Freeman.enlist(), EnlistRank::Levy);
        assert_eq!(Rank::Sergeant.enlist(), EnlistRank::Sergeant);
        assert_eq!(Rank::Knight.enlist(), EnlistRank::Captain);
        assert_eq!(EnlistRank::Captain.rally_cap(), 24);
        assert_eq!(EnlistRank::Sergeant.rally_cap(), 12);
        assert_eq!(EnlistRank::Levy.rally_cap(), 0);
        assert_eq!(Rank::Freeman.min_kills(), 10);
        let freeman = PlayerStats {
            kills: 10,
            ..PlayerStats::default()
        };
        assert_eq!(freeman.rank(), Rank::Freeman);
        let sergeant = PlayerStats {
            captures: 5,
            ..PlayerStats::default()
        };
        assert_eq!(sergeant.renown(), 25);
        assert_eq!(sergeant.rank(), Rank::Sergeant);
        let knight = PlayerStats {
            kills: 20,
            captures: 4,
            defenses: 4,
            ..PlayerStats::default()
        };
        assert_eq!(knight.renown(), 52);
        assert_eq!(knight.rank(), Rank::Knight);
        let banneret = PlayerStats {
            captures: 20,
            ..PlayerStats::default()
        };
        assert_eq!(banneret.rank(), Rank::Banneret);
    }

    #[test]
    fn player_stats_survive_a_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("kingdoms-stats-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = ownership_path(&dir);
        let mut stats = HashMap::new();
        stats.insert(
            "uuid-1".to_owned(),
            PlayerStats {
                kills: 3,
                captures: 1,
                defenses: 2,
                bounties: 1,
                banner_given: true,
            },
        );
        save_state(
            &path,
            &SavedState {
                stats,
                ..SavedState::default()
            },
        )
        .unwrap();
        let back = load_state(&path);
        let got = back.stats.get("uuid-1").expect("stats");
        assert_eq!(got.kills, 3);
        assert_eq!(got.captures, 1);
        assert_eq!(got.defenses, 2);
        assert_eq!(got.bounties, 1);
        assert!(got.banner_given);
        assert_eq!(got.renown(), 22);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn raid_and_repair_survive_a_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("kingdoms-war-raid-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = ownership_path(&dir);
        let mut wars = HashMap::new();
        wars.insert(
            "20261025:0:0".to_owned(),
            SavedTown {
                owner: "alder".to_owned(),
                occupy_hold: 40,
                repair_until: 9000,
                repair_placed: 12,
                gate_breached: true,
                alarm: true,
                repair_jobs: vec![crate::repair::RepairJob {
                    x: 1,
                    y: 64,
                    z: 2,
                    state: 3,
                    band: 0,
                }],
                raid: Some(SavedRaid {
                    id: 9,
                    side: "pillager".to_owned(),
                    raiders: 40,
                    waves: 1,
                    wave: 1,
                    spawned_this_wave: 40,
                    ghosts: vec![SavedGhost {
                        faction: "pillager".to_owned(),
                        x: 1.5,
                        y: 64.0,
                        z: 2.5,
                        bearer: true,
                        raider: true,
                        ..SavedGhost::default()
                    }],
                    ..SavedRaid::default()
                }),
                ..SavedTown::default()
            },
        );
        save_state(
            &path,
            &SavedState {
                wars,
                clock_tick: 1200,
                ..SavedState::default()
            },
        )
        .unwrap();
        let back = load_state(&path);
        let town = back.wars.get("20261025:0:0").expect("town");
        assert_eq!(town.owner, "alder");
        assert_eq!(town.occupy_hold, 40);
        assert_eq!(town.repair_until, 9000);
        assert_eq!(town.repair_placed, 12);
        assert!(town.gate_breached);
        assert_eq!(town.repair_jobs.len(), 1);
        assert_eq!(town.repair_jobs[0].band, 0);
        let raid = town.raid.as_ref().expect("raid");
        assert_eq!(raid.id, 9);
        assert_eq!(raid.ghosts.len(), 1);
        assert!(raid.ghosts[0].bearer);
        assert_eq!(back.clock_tick, 1200);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn second_attach_keeps_live_repair_jobs_off_a_stale_snapshot() {
        let live = HashSet::from(["20261025:0:0".to_owned()]);
        let mut pending = HashMap::new();
        pending.insert(
            "20261025:0:0".to_owned(),
            SavedTown {
                repair_jobs: vec![crate::repair::RepairJob {
                    x: 4,
                    y: 70,
                    z: 5,
                    state: 9,
                    band: 1,
                }],
                repair_placed: 3,
                ..SavedTown::default()
            },
        );
        let mut disk = HashMap::new();
        disk.insert(
            "20261025:0:0".to_owned(),
            SavedTown {
                repair_jobs: Vec::new(),
                repair_placed: 0,
                ..SavedTown::default()
            },
        );
        disk.insert(
            "20261025:1:0".to_owned(),
            SavedTown {
                owner: "raven".to_owned(),
                ..SavedTown::default()
            },
        );
        merge_pending_wars(&live, disk, &mut pending);
        let live_town = pending.get("20261025:0:0").expect("live town kept");
        assert_eq!(live_town.repair_jobs.len(), 1);
        assert_eq!(live_town.repair_placed, 3);
        assert_eq!(
            pending.get("20261025:1:0").map(|t| t.owner.as_str()),
            Some("raven")
        );
    }
}
