//! Void overworld, Hypixel map stamp, and safe spawn footing for live clients.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use pumpkin_core::entity::item::ItemEntity;
use pumpkin_core::entity::player::Player;
use pumpkin_core::entity::{Entity, EntityBase};
use pumpkin_core::net::java::CChunkData;
use pumpkin_core::world::World;
use pumpkin_data::data_component_impl::{DyedColorImpl, EquipmentSlot};
use pumpkin_data::dimension::Dimension;
use pumpkin_data::entity::EntityType;
use pumpkin_data::game_rules::{GameRule, GameRuleValue};
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::{Block, BlockStateId};
use pumpkin_inventory::player::player_inventory::PlayerInventory;
use pumpkin_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::{CRemoveEntities, CSetPlayerInventory};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::world_seed::Seed;
use pumpkin_world::CURRENT_MC_DATA_VERSION;
use pumpkin_world::generation::generator::{FlatLayer, WorldGenerator};
use pumpkin_world::generation::get_world_gen;
use pumpkin_world::generation::hooks::{ChunkDecorationContext, ChunkDecorator};
use pumpkin_world::world::BlockFlags;
use pumpkin_world::world_info::data_files::write_world_gen_settings;
use pumpkin_world::world_info::{BiomeSource, GeneratorSettings, WorldGenSettings};
use rustc_hash::{FxHashMap, FxHashSet};
use tracing::{info, warn};
use uuid::Uuid;

use crate::arena::{Arena, BlockPos3};
use crate::catalog::BwBlock;
use crate::map::{MapConfig, Vec3};
use crate::team::TeamColor;

fn stamp_flags() -> BlockFlags {
    BlockFlags::NOTIFY_LISTENERS
        | BlockFlags::FORCE_STATE
        | BlockFlags::SKIP_DROPS
        | BlockFlags::SKIP_BLOCK_ADDED_CALLBACK
        | BlockFlags::SKIP_BLOCK_ENTITY_REPLACED_CALLBACK
        | BlockFlags::UPDATE_KNOWN_SHAPE
}

pub const NOON_TICK: i64 = 6000;

/// Bright noon, no rain, clocks frozen. Called every tick so long matches stay day.
pub fn pin_daylight(world: &World) {
    world.set_game_rule(&GameRule::AdvanceTime, GameRuleValue::Bool(false));
    world.set_game_rule(&GameRule::AdvanceWeather, GameRuleValue::Bool(false));
    world.set_time_of_day(NOON_TICK);
    if world.is_raining() {
        world.set_raining(false);
    }
    if world.is_thundering() {
        world.set_thundering(false);
    }
}

#[must_use]
pub fn is_bright_day(world: &World) -> bool {
    let t = world.get_time_of_day().rem_euclid(24_000);
    (0..12_000).contains(&t) && !world.is_raining() && !world.is_thundering()
}

static STAMP: OnceLock<RwLock<StampIndex>> = OnceLock::new();

#[derive(Default, Clone)]
struct StampIndex {
    by_chunk: FxHashMap<(i32, i32), Vec<(i32, i32, i32, BlockStateId)>>,
}

fn stamp_index() -> &'static RwLock<StampIndex> {
    STAMP.get_or_init(|| RwLock::new(StampIndex::default()))
}

/// Superflat `the_void`: air only, no dirt, stone, grass, or bedrock.
#[must_use]
pub fn void_world_gen_settings(seed: Seed) -> WorldGenSettings {
    let mut settings = WorldGenSettings::from_preset_name("flat", seed)
        .unwrap_or_else(|| WorldGenSettings::new(seed));
    if let Some(overworld) = settings.dimensions.get_mut("minecraft:overworld") {
        overworld.generator.generator_type = "minecraft:flat".to_string();
        overworld.generator.settings = Some(GeneratorSettings::Compound(serde_json::json!({
            "biome": "minecraft:the_void",
            "features": false,
            "lakes": false,
            "layers": [{"block": "minecraft:air", "height": 1}],
            "structure_overrides": []
        })));
        overworld.generator.biome_source = Some(BiomeSource::Fixed {
            biome: "minecraft:the_void".to_string(),
            biome_type: "minecraft:fixed".to_string(),
        });
    }
    settings
}

/// True when overworld generation is already a void superflat.
#[must_use]
pub fn is_void_overworld(settings: &WorldGenSettings) -> bool {
    let Some(overworld) = settings.dimensions.get("minecraft:overworld") else {
        return false;
    };
    if overworld.generator.generator_type != "minecraft:flat" {
        return false;
    }
    let Some(flat) = overworld
        .generator
        .settings
        .as_ref()
        .and_then(GeneratorSettings::as_flat_settings)
    else {
        return false;
    };
    flat.layers.iter().all(|layer| {
        let name = layer
            .block
            .strip_prefix("minecraft:")
            .unwrap_or(&layer.block);
        name == "air" || name == "void_air" || name == "cave_air"
    })
}

/// Writes void gen settings and drops saved vanilla region files so an old `world/`
/// folder boots as a void Bedwars world instead of hills and trees.
pub fn prepare_world_folder(world_path: &Path, seed: Seed, lobby: Vec3) {
    let settings = void_world_gen_settings(seed);
    if let Err(err) = write_world_gen_settings(world_path, &settings, CURRENT_MC_DATA_VERSION) {
        warn!("Bedwars: could not write void world gen settings: {err}");
    }
    let already_void = pumpkin_world::world_info::data_files::read_world_gen_settings(world_path)
        .is_some_and(|s| is_void_overworld(&s));
    let marker = world_path.join("bedwars-void");
    let marked = marker.exists();
    if !already_void || !marked {
        for name in ["region", "entities", "poi"] {
            let dir = world_path.join(name);
            if dir.exists() {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => info!(
                        "Bedwars: cleared {} so vanilla chunks cannot load",
                        dir.display()
                    ),
                    Err(err) => warn!("Bedwars: failed to clear {}: {err}", dir.display()),
                }
            }
        }
        if let Err(err) = std::fs::write(
            &marker,
            format!("{} {} {}\n", lobby.x as i32, lobby.y as i32, lobby.z as i32),
        ) {
            warn!("Bedwars: could not write void marker: {err}");
        }
    }
}

/// Flat void generator used after the world is already open.
#[must_use]
pub fn void_generator(seed: Seed) -> Box<WorldGenerator> {
    get_world_gen(
        seed,
        Dimension::OVERWORLD,
        true,
        vec![FlatLayer {
            block: "minecraft:air".to_string(),
            height: 1,
        }],
        "minecraft:the_void".to_string(),
    )
}

/// Installs the void generator and the map-stamp decorator on a live level.
pub fn install_void_generator(world: &Arc<World>) {
    let generator = void_generator(world.level.seed);
    world.level.set_world_gen(Arc::from(generator));
    world
        .level
        .register_chunk_decorator(Arc::new(ArenaDecorator));
}

struct ArenaDecorator;

impl ChunkDecorator for ArenaDecorator {
    fn decorate(&self, ctx: &mut ChunkDecorationContext<'_>) {
        let key = (ctx.chunk_x(), ctx.chunk_z());
        let blocks = {
            let guard = stamp_index()
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.by_chunk.get(&key).cloned()
        };
        let Some(blocks) = blocks else {
            return;
        };
        for (x, y, z, state) in blocks {
            ctx.set_block_state(x, y, z, state.to_state());
        }
    }
}

/// Rebuild the generation stamp from the live arena, airing leftover cells.
pub fn publish_stamp(arena: &Arena) {
    let blocks: Vec<(BlockPos3, BwBlock)> = arena.live.iter().map(|(p, b)| (*p, *b)).collect();
    let _ = replace_stamp(&blocks, &[]);
}

/// Convert a Bedwars block into a modern state id.
#[must_use]
pub fn block_state_id(block: BwBlock) -> BlockStateId {
    match block {
        BwBlock::Map(id) => BlockStateId::new_or_air(id),
        BwBlock::Air => Block::AIR.default_state.id,
        other => Block::from_name(other.modern_name())
            .map(|b| b.default_state.id)
            .unwrap_or(Block::AIR.default_state.id),
    }
}

/// Carpet is a walkable pad, not a body that needs carving out of the island.
#[must_use]
fn is_passable_feet(block: BwBlock) -> bool {
    if block.is_air() {
        return true;
    }
    if let BwBlock::Map(id) = block {
        return Block::from_state_id(BlockStateId::new_or_air(id))
            .name
            .contains("carpet");
    }
    false
}

/// Solid floor, passable feet (air or carpet), air at head.
#[must_use]
pub fn is_safe_standing(arena: &Arena, x: i32, y: i32, z: i32) -> bool {
    arena.solid((x, y - 1, z))
        && is_passable_feet(arena.get((x, y, z)))
        && !arena.solid((x, y + 1, z))
}

/// Exact `map.toml` pad. Match start and respawn use this, not a nearby search.
#[must_use]
pub fn exact_spawn(spawn: Vec3) -> Vector3<f64> {
    Vector3::new(spawn.x, spawn.y, spawn.z)
}

/// Standing position with solid footing and two air blocks, or a stamped pad.
#[must_use]
pub fn safe_spawn(arena: &Arena, spawn: Vec3) -> Vector3<f64> {
    let bx = spawn.x.floor() as i32;
    let by = spawn.y.floor() as i32;
    let bz = spawn.z.floor() as i32;
    if is_safe_standing(arena, bx, by, bz) {
        return Vector3::new(f64::from(bx) + 0.5, f64::from(by), f64::from(bz) + 0.5);
    }
    for dy in -4..16 {
        for dx in -4..=4 {
            for dz in -4..=4 {
                let x = bx + dx;
                let y = by + dy;
                let z = bz + dz;
                if is_safe_standing(arena, x, y, z) {
                    return Vector3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
                }
            }
        }
    }
    Vector3::new(f64::from(bx) + 0.5, f64::from(by), f64::from(bz) + 0.5)
}

/// Stamp a glass pad and clear body/head air at `feet` if the column is not already safe.
pub fn stamp_safe_pad(arena: &mut Arena, feet: Vec3, radius: i32) {
    let bx = feet.x.floor() as i32;
    let by = feet.y.floor() as i32;
    let bz = feet.z.floor() as i32;
    if is_safe_standing(arena, bx, by, bz) {
        return;
    }
    let glass = BwBlock::Map(Block::GLASS.default_state.id.as_u16());
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            arena.insert_original((bx + dx, by - 1, bz + dz), glass);
            arena.insert_original((bx + dx, by, bz + dz), BwBlock::Air);
            arena.insert_original((bx + dx, by + 1, bz + dz), BwBlock::Air);
        }
    }
}

pub const LOBBY_PAD_RADIUS: i32 = 3;
pub const LOBBY_WALL_HEIGHT: i32 = 3;

fn barrier_block() -> BwBlock {
    BwBlock::Map(Block::BARRIER.default_state.id.as_u16())
}

#[must_use]
pub fn is_barrier(block: BwBlock) -> bool {
    block_state_id(block) == Block::BARRIER.default_state.id
}

/// Glass floor only where the column is empty; barriers occupy air, never map blocks.
pub fn stamp_lobby_cage(arena: &mut Arena, map: &MapConfig) {
    let r = LOBBY_PAD_RADIUS;
    let h = LOBBY_WALL_HEIGHT;
    let bx = map.lobby.x.floor() as i32;
    let by = map.lobby.y.floor() as i32;
    let bz = map.lobby.z.floor() as i32;
    let glass = BwBlock::Map(Block::GLASS.default_state.id.as_u16());
    let barrier = barrier_block();
    for dx in -r..=r {
        for dz in -r..=r {
            let floor = (bx + dx, by - 1, bz + dz);
            if !arena.solid(floor) {
                arena.insert_original(floor, glass);
            }
            let edge = dx.abs() == r || dz.abs() == r;
            if edge {
                for dy in 0..h {
                    place_live_if_air(arena, (bx + dx, by + dy, bz + dz), barrier);
                }
            }
            place_live_if_air(arena, (bx + dx, by + h, bz + dz), barrier);
        }
    }
}

fn place_live_if_air(arena: &mut Arena, pos: BlockPos3, block: BwBlock) {
    if arena.get(pos).is_air() {
        arena.live.insert(pos, block);
    }
}

fn restore_original_cell(arena: &mut Arena, pos: BlockPos3) {
    let orig = arena.original.get(&pos).copied().unwrap_or(BwBlock::Air);
    arena.live.insert(pos, orig);
}

fn lobby_cage_cells(map: &MapConfig) -> Vec<BlockPos3> {
    let r = LOBBY_PAD_RADIUS;
    let h = LOBBY_WALL_HEIGHT;
    let bx = map.lobby.x.floor() as i32;
    let by = map.lobby.y.floor() as i32;
    let bz = map.lobby.z.floor() as i32;
    let mut cells = Vec::new();
    for dx in -r..=r {
        for dz in -r..=r {
            let edge = dx.abs() == r || dz.abs() == r;
            if edge {
                for dy in 0..h {
                    cells.push((bx + dx, by + dy, bz + dz));
                }
            }
            cells.push((bx + dx, by + h, bz + dz));
        }
    }
    cells
}

/// Drop temporary barriers, restoring the original map cell (never punch a hole in the tower).
pub fn clear_lobby_cage(arena: &mut Arena, map: &MapConfig) {
    if map.lobby.y > map.build_max.y + 0.5 {
        return;
    }
    for pos in lobby_cage_cells(map) {
        if is_barrier(arena.get(pos)) {
            restore_original_cell(arena, pos);
        }
    }
}

/// Write original map blocks back over a previously stamped lobby cage.
pub fn unstamp_lobby_cage(world: &Arc<World>, map: &MapConfig, arena: &Arena) {
    if map.lobby.y > map.build_max.y + 0.5 {
        return;
    }
    for pos in lobby_cage_cells(map) {
        let orig = arena.original.get(&pos).copied().unwrap_or(BwBlock::Air);
        world.set_block_state(
            &BlockPos(Vector3::new(pos.0, pos.1, pos.2)),
            block_state_id(orig),
            stamp_flags(),
        );
    }
}

/// True when every perimeter column is a 3-tall barrier wall plus ceiling.
#[must_use]
pub fn lobby_cage_closed(arena: &Arena, map: &MapConfig) -> bool {
    let r = LOBBY_PAD_RADIUS;
    let h = LOBBY_WALL_HEIGHT;
    let bx = map.lobby.x.floor() as i32;
    let by = map.lobby.y.floor() as i32;
    let bz = map.lobby.z.floor() as i32;
    for dx in -r..=r {
        for dz in -r..=r {
            let edge = dx.abs() == r || dz.abs() == r;
            if edge {
                for dy in 0..h {
                    if !is_barrier(arena.get((bx + dx, by + dy, bz + dz))) {
                        return false;
                    }
                }
            }
            if !is_barrier(arena.get((bx + dx, by + h, bz + dz))) {
                return false;
            }
        }
    }
    is_safe_standing(arena, bx, by, bz)
}

/// Lobby platform plus a pad at every team island spawn.
pub fn ensure_spawn_footing(arena: &mut Arena, map: &MapConfig) {
    stamp_lobby_cage(arena, map);
    for color in TeamColor::ALL {
        stamp_safe_pad(arena, map.team(color).spawn, 1);
    }
}

/// Fetch chunks then write `blocks` into the live Pumpkin world.
pub fn stamp_into_world(world: &Arc<World>, blocks: &[(BlockPos3, BwBlock)]) {
    stamp_replacing(world, blocks, &[]);
}

/// Stamp `blocks`, airing every previously stamped or `extra_clear` cell that is not in the new map.
pub fn stamp_replacing(
    world: &Arc<World>,
    blocks: &[(BlockPos3, BwBlock)],
    extra_clear: &[BlockPos3],
) {
    stamp_replacing_with(world, blocks, extra_clear, false);
}

/// Like [`stamp_replacing`], and drop saved region files so unloaded old-map chunks cannot reload.
pub fn stamp_replacing_wiping_disk(
    world: &Arc<World>,
    blocks: &[(BlockPos3, BwBlock)],
    extra_clear: &[BlockPos3],
) {
    stamp_replacing_with(world, blocks, extra_clear, true);
}

fn stamp_replacing_with(
    world: &Arc<World>,
    blocks: &[(BlockPos3, BwBlock)],
    extra_clear: &[BlockPos3],
    wipe_disk: bool,
) {
    despawn_non_players(world);
    let owned = replace_stamp(blocks, extra_clear);
    if wipe_disk {
        wipe_saved_chunk_files(world);
    }
    apply_void_stamp_loaded(world, &owned);
    despawn_non_players(world);
    let world = world.clone();
    let level = world.level.clone();
    let _ = level.spawn_task(async move {
        fetch_and_stamp_unloaded(&world, &owned).await;
    });
}

/// Positions currently in the published stamp (solids and leftover air).
#[must_use]
pub fn stamped_positions() -> Vec<BlockPos3> {
    let guard = stamp_index()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .by_chunk
        .values()
        .flat_map(|cells| cells.iter().map(|(x, y, z, _)| (*x, *y, *z)))
        .collect()
}

/// Replace the chunk-decorator stamp. Leftover previous-map cells become air.
pub fn replace_stamp(
    blocks: &[(BlockPos3, BwBlock)],
    extra_clear: &[BlockPos3],
) -> Vec<(BlockPos3, BlockStateId)> {
    let air = Block::AIR.default_state.id;
    let mut leftover: FxHashSet<BlockPos3> = extra_clear.iter().copied().collect();
    {
        let guard = stamp_index()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for cells in guard.by_chunk.values() {
            for (x, y, z, _) in cells {
                leftover.insert((*x, *y, *z));
            }
        }
    }
    let mut next: FxHashMap<BlockPos3, BlockStateId> = FxHashMap::default();
    for (pos, block) in blocks {
        leftover.remove(pos);
        next.insert(*pos, block_state_id(*block));
    }
    let mut out = Vec::with_capacity(leftover.len() + next.len());
    for pos in leftover {
        out.push((pos, air));
    }
    for (pos, state) in next {
        out.push((pos, state));
    }
    let mut by_chunk: FxHashMap<(i32, i32), Vec<(i32, i32, i32, BlockStateId)>> =
        FxHashMap::default();
    for (pos, state) in &out {
        by_chunk
            .entry((pos.0 >> 4, pos.2 >> 4))
            .or_default()
            .push((pos.0, pos.1, pos.2, *state));
    }
    *stamp_index()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = StampIndex { by_chunk };
    out
}

/// Remove every non-player entity (drops, villagers, holograms, leftover bots).
pub fn despawn_non_players(world: &World) {
    let humans: FxHashSet<Uuid> = world
        .players
        .load()
        .iter()
        .map(|p| p.gameprofile.id)
        .collect();
    let mut ids = Vec::new();
    for entity in world.entities.load().iter() {
        let base = entity.get_entity();
        if humans.contains(&base.entity_uuid) {
            continue;
        }
        ids.push(base.entity_id);
        base.remove();
    }
    if ids.is_empty() {
        return;
    }
    world.broadcast_packet_all(&CRemoveEntities::new(
        &ids.iter().map(|&id| VarInt(id)).collect::<Vec<_>>(),
    ));
}

fn solids_by_chunk(
    blocks: &[(BlockPos3, BlockStateId)],
) -> FxHashMap<(i32, i32), Vec<(BlockPos3, BlockStateId)>> {
    let air = Block::AIR.default_state.id;
    let mut by_chunk: FxHashMap<(i32, i32), Vec<(BlockPos3, BlockStateId)>> = FxHashMap::default();
    for (pos, state) in blocks {
        if *state == air {
            continue;
        }
        by_chunk
            .entry((pos.0 >> 4, pos.2 >> 4))
            .or_default()
            .push((*pos, *state));
    }
    by_chunk
}

fn reset_chunk_keys(world: &World, blocks: &[(BlockPos3, BlockStateId)]) -> Vec<(i32, i32)> {
    let mut keys: FxHashSet<(i32, i32)> = world
        .level
        .loaded_chunks
        .iter()
        .map(|entry| (entry.key().x, entry.key().y))
        .collect();
    for (pos, _) in blocks {
        keys.insert((pos.0 >> 4, pos.2 >> 4));
    }
    let mut keys: Vec<(i32, i32)> = keys.into_iter().collect();
    keys.sort_unstable_by_key(|(x, z)| x.saturating_mul(*x).saturating_add(z.saturating_mul(*z)));
    keys
}

/// Section-level void then batch-stamp. Never walks the column with `set_block_state`.
pub fn void_stamp_chunk(
    chunk: &pumpkin_world::chunk::ChunkData,
    cells: &[(BlockPos3, BlockStateId)],
) {
    chunk.fill_air();
    if cells.is_empty() {
        return;
    }
    chunk.set_blocks_batch(cells.iter().map(|(pos, state)| {
        (
            pos.0.rem_euclid(16) as usize,
            pos.1,
            pos.2.rem_euclid(16) as usize,
            *state,
        )
    }));
}

fn rewrite_and_resend_chunk(world: &World, key: (i32, i32), cells: &[(BlockPos3, BlockStateId)]) {
    let pos = Vector2::new(key.0, key.1);
    let Some(chunk) = world.level.read_chunk_sync(&pos, |chunk| {
        void_stamp_chunk(chunk, cells);
        chunk.clone()
    }) else {
        return;
    };
    world.block_entities.remove(&pos);
    world.level.chunks_with_scheduled_ticks.remove(&pos);
    world.broadcast_to_chunk_except(pos, &[], &CChunkData(chunk.as_ref()));
}

fn apply_void_stamp_loaded(world: &World, blocks: &[(BlockPos3, BlockStateId)]) {
    let by_chunk = solids_by_chunk(blocks);
    for key in reset_chunk_keys(world, blocks) {
        let cells = by_chunk.get(&key).map_or(&[][..], Vec::as_slice);
        rewrite_and_resend_chunk(world, key, cells);
    }
}

async fn fetch_and_stamp_unloaded(world: &Arc<World>, blocks: &[(BlockPos3, BlockStateId)]) {
    let loaded: FxHashSet<(i32, i32)> = world
        .level
        .loaded_chunks
        .iter()
        .map(|entry| (entry.key().x, entry.key().y))
        .collect();
    let by_chunk = solids_by_chunk(blocks);
    let mut keys: Vec<(i32, i32)> = by_chunk
        .keys()
        .copied()
        .filter(|key| !loaded.contains(key))
        .collect();
    keys.sort_unstable_by_key(|(x, z)| x.saturating_mul(*x).saturating_add(z.saturating_mul(*z)));
    for key in keys {
        world
            .level
            .get_or_fetch_chunk(Vector2::new(key.0, key.1), |_| ())
            .await;
        let cells = by_chunk.get(&key).map_or(&[][..], Vec::as_slice);
        rewrite_and_resend_chunk(world, key, cells);
    }
}

fn wipe_saved_chunk_files(world: &World) {
    let folder = world.level.level_folder.as_ref();
    for dir in [
        &folder.region_folder,
        &folder.entities_folder,
        &folder.poi_folder,
    ] {
        if !dir.exists() {
            continue;
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => info!(
                "Bedwars: cleared {} so old map chunks cannot reload",
                dir.display()
            ),
            Err(err) => warn!("Bedwars: failed to clear {}: {err}", dir.display()),
        }
    }
}

fn playable_chunk_coords(map: &MapConfig) -> Vec<(i32, i32)> {
    let mut coords = Vec::new();
    let mut push = |v: Vec3| {
        coords.push((v.x.floor() as i32 >> 4, v.z.floor() as i32 >> 4));
    };
    push(map.lobby);
    for color in TeamColor::ALL {
        let team = map.team(color);
        push(team.spawn);
        push(team.bed);
        push(team.forge);
        push(team.shop);
        push(team.upgrades);
    }
    coords.sort_unstable();
    coords.dedup();
    coords
}

/// Ticket and generate lobby plus every team island before a live client lands there.
pub fn request_playable_chunks(world: &Arc<World>, map: &MapConfig) {
    let coords = playable_chunk_coords(map);
    {
        let mut lock = world
            .level
            .chunk_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (x, z) in &coords {
            lock.add_force_ticket(Vector2::new(*x, *z));
        }
        lock.send_change();
    }
    let world = world.clone();
    let level = world.level.clone();
    let _ = level.spawn_task(async move {
        for (x, z) in coords {
            world
                .level
                .get_or_fetch_chunk(Vector2::new(x, z), |_| ())
                .await;
        }
    });
}

/// Wait until lobby and island columns are in `loaded_chunks`.
pub async fn fetch_playable_chunks(world: &Arc<World>, map: &MapConfig) {
    for (x, z) in playable_chunk_coords(map) {
        world
            .level
            .get_or_fetch_chunk(Vector2::new(x, z), |_| ())
            .await;
    }
}

fn send_landing_chunk(player: &Player) {
    let world = player.world();
    let Some(player) = world.get_player_by_uuid(player.gameprofile.id) else {
        return;
    };
    let world_c = world.clone();
    let level = world.level.clone();
    let _ = level.spawn_task(async move {
        world_c.send_center_chunk(&player).await;
        reveal_entities_to_players(&world_c);
    });
}

/// Apply only the positions whose live value differs from `applied`.
#[allow(clippy::implicit_hasher)]
pub fn sync_live_blocks(
    world: &Arc<World>,
    arena: &Arena,
    applied: &mut FxHashMap<BlockPos3, BwBlock>,
) {
    let mut dirty: Vec<(BlockPos3, BlockStateId)> = Vec::new();
    for (pos, block) in &arena.live {
        if applied.get(pos) == Some(block) {
            continue;
        }
        dirty.push((*pos, block_state_id(*block)));
        applied.insert(*pos, *block);
    }
    let stale: Vec<BlockPos3> = applied
        .keys()
        .copied()
        .filter(|pos| !arena.live.contains_key(pos))
        .collect();
    for pos in stale {
        dirty.push((pos, Block::AIR.default_state.id));
        applied.remove(&pos);
    }
    if dirty.is_empty() {
        return;
    }
    for (pos, state) in &dirty {
        world.set_block_state(
            &BlockPos(Vector3::new(pos.0, pos.1, pos.2)),
            *state,
            stamp_flags(),
        );
    }
}

/// How close two positions must be to treat a second teleport as a no-op.
const TELEPORT_EPS: f64 = 0.05;

fn pending_teleports() -> &'static Mutex<FxHashMap<Uuid, Vector3<f64>>> {
    static PENDING: OnceLock<Mutex<FxHashMap<Uuid, Vector3<f64>>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(FxHashMap::default()))
}

fn pending_lock() -> std::sync::MutexGuard<'static, FxHashMap<Uuid, Vector3<f64>>> {
    pending_teleports()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[must_use]
fn same_pos(a: Vector3<f64>, b: Vector3<f64>) -> bool {
    (a.x - b.x).abs() < TELEPORT_EPS
        && (a.y - b.y).abs() < TELEPORT_EPS
        && (a.z - b.z).abs() < TELEPORT_EPS
}

/// True when a new `CPlayerPosition` would not overwrite an in-flight teleport id.
///
/// Pumpkin's join path sends teleport id 1 from `spawn_java_player`, then fires
/// `PlayerJoinEvent`. A second `request_teleport` there overwrites `awaiting_teleport`
/// so the client's `ConfirmTeleportation` for id 1 is kicked as `Wrong teleport id`.
#[must_use]
pub fn can_send_teleport(player: &Player) -> bool {
    if !player.has_client_loaded() {
        return false;
    }
    player
        .awaiting_teleport
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_none()
}

/// Drop a queued destination (leave, or after the packet is sent).
pub fn clear_pending_teleport(uuid: Uuid) {
    pending_lock().remove(&uuid);
}

/// Drop every queued destination. Tests reset the process-wide match director with this.
pub fn clear_all_pending_teleports() {
    pending_lock().clear();
}

/// Teleport a connected Java client without colliding with an in-flight teleport id.
///
/// `set_pos` alone does not send a teleport packet. `request_teleport` sends one and
/// stores the new id in `awaiting_teleport`. Vanilla confirms every id in order, so we
/// only send when the previous id is confirmed and `SPlayerLoaded` has arrived.
pub fn teleport_player(player: &Player, pos: Vector3<f64>) {
    let uuid = player.gameprofile.id;
    if !can_send_teleport(player) {
        pending_lock().insert(uuid, pos);
        return;
    }
    pending_lock().remove(&uuid);
    let current = player.living_entity.entity.pos.load();
    if same_pos(current, pos) {
        return;
    }
    let yaw = player.living_entity.entity.yaw.load();
    let pitch = player.living_entity.entity.pitch.load();
    player.request_teleport(pos, yaw, pitch);
    // Join uses `World::send_center_chunk` so the landing column is on the wire
    // before batches. `/bw start` and respawn must do the same or the client
    // sits in an unsent island chunk and never receives bot/NPC spawn packets.
    send_landing_chunk(player);
}

/// Pair every connected player with nearby tracked entities.
///
/// Bots and shopkeepers often spawn while island chunks are still in flight. Vanilla
/// `isChunkTracked` skips the spawn packet until the chunk is ready, and there is no
/// retry until the next chunk send. Re-pairing after teleports and each tick closes that gap.
pub fn reveal_entities_to_players(world: &World) {
    for player in world.players.load().iter() {
        world
            .entity_tracker
            .pair_new_player_with_tracked_entities(player, world);
    }
}

/// Send queued teleports once the client has confirmed the previous id and loaded.
pub fn flush_pending_teleports(world: &World) {
    let snapshot: Vec<(Uuid, Vector3<f64>)> = pending_lock()
        .iter()
        .map(|(uuid, pos)| (*uuid, *pos))
        .collect();
    for (uuid, pos) in snapshot {
        let Some(player) = world.get_player_by_uuid(uuid) else {
            continue;
        };
        if can_send_teleport(&player) {
            teleport_player(&player, pos);
        }
    }
}

/// Wooden sword and team-dyed leather armor.
pub fn equip_starter(player: &Player, team: TeamColor) {
    let sword = ItemStack::new(1, &Item::WOODEN_SWORD);
    player.inventory.set_held_item(sword.clone());
    player.sync_hand_slot(player.inventory.get_selected_slot() as usize, sword);
    let rgb = team.leather_color_rgb();
    let pieces = [
        (EquipmentSlot::HEAD, &Item::LEATHER_HELMET),
        (EquipmentSlot::CHEST, &Item::LEATHER_CHESTPLATE),
        (EquipmentSlot::LEGS, &Item::LEATHER_LEGGINGS),
        (EquipmentSlot::FEET, &Item::LEATHER_BOOTS),
    ];
    for (slot, item) in pieces {
        let mut stack = ItemStack::new(1, item);
        stack.set_data_component(DyedColorImpl { rgb });
        {
            let mut eq = player
                .inventory
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            eq.put(&slot, stack.clone());
        }
        let inv_slot = slot.get_offset_entity_slot_id(PlayerInventory::MAIN_SIZE as i32);
        player
            .living_entity
            .send_equipment_changes(&[(slot, stack.clone())]);
        player.try_send_slot_set_packet(&CSetPlayerInventory::new(
            VarInt(inv_slot),
            &ItemStackSerializer::from(stack),
        ));
    }
}

/// Visible generator drops so Java clients see iron/gold/diamond/emerald on the pads.
pub fn spawn_generator_drops(world: &Arc<World>, map: &MapConfig) {
    for color in TeamColor::ALL {
        let forge = map.team(color).forge;
        drop_item(world, forge, &Item::IRON_INGOT, 8);
        drop_item(world, forge, &Item::GOLD_INGOT, 2);
    }
    for d in &map.diamonds {
        drop_item(world, *d, &Item::DIAMOND, 1);
    }
    for e in &map.emeralds {
        drop_item(world, *e, &Item::EMERALD, 1);
    }
}

fn drop_item(world: &Arc<World>, at: Vec3, item: &'static Item, count: u8) {
    let pos = Vector3::new(at.x, at.y + 0.4, at.z);
    let entity = Entity::new(world.clone(), pos, &EntityType::ITEM);
    let stack = ItemStack::new(count, item);
    let dropped = ItemEntity::new_with_velocity(entity, stack, Vector3::new(0.0, 0.0, 0.0), 20);
    let base: Arc<dyn EntityBase> = Arc::new(dropped);
    let _ = world.spawn_entity(base);
}

/// Used by tests: every required spawn has solid + 2 air after footing.
#[must_use]
pub fn spawn_footing_ok(arena: &Arena, map: &MapConfig) -> bool {
    let lobby = safe_spawn(arena, map.lobby);
    if !is_safe_standing(
        arena,
        lobby.x.floor() as i32,
        lobby.y.floor() as i32,
        lobby.z.floor() as i32,
    ) {
        return false;
    }
    TeamColor::ALL.iter().all(|color| {
        let spawn = exact_spawn(map.team(*color).spawn);
        is_safe_standing(
            arena,
            spawn.x.floor() as i32,
            spawn.y.floor() as i32,
            spawn.z.floor() as i32,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{self, MapConfig};
    use pumpkin_world::generation::proto_chunk::ProtoChunk;
    use pumpkin_world::world_info::data_files::read_world_gen_settings;

    #[test]
    fn void_settings_are_flat_air() {
        let settings = void_world_gen_settings(Seed(1));
        assert!(is_void_overworld(&settings));
        let overworld = settings.dimensions.get("minecraft:overworld").unwrap();
        assert_eq!(overworld.generator.generator_type, "minecraft:flat");
        let flat = overworld
            .generator
            .settings
            .as_ref()
            .unwrap()
            .as_flat_settings()
            .unwrap();
        assert_eq!(flat.biome, "minecraft:the_void");
        assert_eq!(flat.layers.len(), 1);
        assert!(flat.layers[0].block.contains("air"));
    }

    #[test]
    fn void_flat_chunk_has_no_vanilla_ground() {
        let generator = void_generator(Seed(42));
        let mut chunk = ProtoChunk::new(0, 0, generator.as_ref());
        let WorldGenerator::Flat(flat) = generator.as_ref() else {
            panic!("expected flat void generator");
        };
        flat.step_to_biomes(&mut chunk);
        flat.step_to_noise(&mut chunk);
        for y in [-64, 0, 64, 128] {
            let id = chunk.get_block_state(&Vector3::new(8, y, 8));
            assert_eq!(id, Block::AIR.default_state.id, "y={y} should be air");
            assert_ne!(id, Block::STONE.default_state.id);
            assert_ne!(id, Block::DIRT.default_state.id);
            assert_ne!(id, Block::GRASS_BLOCK.default_state.id);
            assert_ne!(id, Block::BEDROCK.default_state.id);
        }
    }

    #[test]
    fn prepare_world_folder_wipes_vanilla_regions() {
        let dir = std::env::temp_dir().join(format!("pumpkin-bedwars-void-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("region")).unwrap();
        std::fs::write(dir.join("region").join("r.0.0.mca"), b"vanilla").unwrap();
        prepare_world_folder(&dir, Seed(0), Vec3::new(0.5, 90.0, 0.5));
        assert!(!dir.join("region").exists());
        assert!(dir.join("bedwars-void").exists());
        let settings = read_world_gen_settings(&dir).expect("void gen settings");
        assert!(is_void_overworld(&settings));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn decorate_at(chunk_x: i32, chunk_z: i32, x: i32, y: i32, z: i32) -> BlockStateId {
        let generator = void_generator(Seed(1));
        let mut chunk = ProtoChunk::new(chunk_x, chunk_z, generator.as_ref());
        let WorldGenerator::Flat(flat) = generator.as_ref() else {
            panic!("expected flat");
        };
        flat.step_to_biomes(&mut chunk);
        flat.step_to_noise(&mut chunk);
        let mut ctx = ChunkDecorationContext::new(&mut chunk, 1);
        ArenaDecorator.decorate(&mut ctx);
        chunk.get_block_state(&Vector3::new(x, y, z))
    }

    fn sand() -> BlockStateId {
        Block::SAND.default_state.id
    }

    #[test]
    fn void_stamp_clears_fallen_sand_and_untracked_blocks() {
        let chunk = pumpkin_world::chunk::ChunkData::empty(0, 0);
        chunk.set_block_absolute_y(
            10,
            70,
            10,
            Block::from_name("red_wool").unwrap().default_state.id,
        );
        chunk.set_block_absolute_y(10, 40, 10, sand());
        chunk.set_block_absolute_y(12, 55, 12, Block::STONE.default_state.id);
        let started = std::time::Instant::now();
        let blue = Block::from_name("blue_wool").unwrap().default_state.id;
        void_stamp_chunk(&chunk, &[((4, 71, 4), blue)]);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(50),
            "map switch must void the chunk in one shot, not walk set_block_state"
        );
        assert_eq!(
            chunk.section.get_block_absolute_y(10, 70, 10),
            Some(Block::AIR.default_state.id),
            "old stamp wool must be gone"
        );
        assert_eq!(
            chunk.section.get_block_absolute_y(10, 40, 10),
            Some(Block::AIR.default_state.id),
            "sand that fell below the stamp must be gone"
        );
        assert_eq!(
            chunk.section.get_block_absolute_y(12, 55, 12),
            Some(Block::AIR.default_state.id),
            "untracked leftover in the arena chunk must be gone"
        );
        assert_eq!(
            chunk.section.get_block_absolute_y(4, 71, 4),
            Some(blue),
            "new map block must stamp after the void"
        );
    }

    #[test]
    fn void_stamp_writes_new_map_into_the_same_chunk() {
        let chunk = pumpkin_world::chunk::ChunkData::empty(0, 0);
        chunk.set_block_absolute_y(4, 70, 4, sand());
        let blue = Block::from_name("blue_wool").unwrap().default_state.id;
        void_stamp_chunk(&chunk, &[((4, 71, 4), blue)]);
        assert_eq!(
            chunk.section.get_block_absolute_y(4, 70, 4),
            Some(Block::AIR.default_state.id)
        );
        assert_eq!(chunk.section.get_block_absolute_y(4, 71, 4), Some(blue));
    }

    #[test]
    fn switching_maps_clears_old_stamp_to_air() {
        let mut eastwood = Arena::new(FxHashMap::default(), 0);
        eastwood.insert_original((10, 70, 10), BwBlock::Wool(TeamColor::Red));
        eastwood.insert_original((11, 70, 10), BwBlock::EndStone);
        publish_stamp(&eastwood);
        let red = Block::from_name("red_wool").unwrap().default_state.id;
        assert_eq!(decorate_at(0, 0, 10, 70, 10), red);

        let mut chained = Arena::new(FxHashMap::default(), 0);
        chained.insert_original((40, 71, 40), BwBlock::Wool(TeamColor::Blue));
        let mut extra: Vec<BlockPos3> = eastwood.live.keys().copied().collect();
        extra.push((12, 70, 12));
        let blocks: Vec<_> = chained.live.iter().map(|(p, b)| (*p, *b)).collect();
        let written = replace_stamp(&blocks, &extra);
        assert!(
            written
                .iter()
                .any(|(pos, state)| *pos == (10, 70, 10) && *state == Block::AIR.default_state.id),
            "old eastwood cell must be aired in the replacement stamp"
        );
        assert!(
            written
                .iter()
                .any(|(pos, state)| *pos == (12, 70, 12) && *state == Block::AIR.default_state.id),
            "player-placed leftover must be aired in the replacement stamp"
        );
        assert!(
            written.iter().any(|(pos, _)| *pos == (40, 71, 40)),
            "new chained cell must be in the replacement stamp"
        );

        assert_eq!(
            decorate_at(0, 0, 10, 70, 10),
            Block::AIR.default_state.id,
            "decorator must air leftover eastwood blocks"
        );
        assert_eq!(decorate_at(0, 0, 11, 70, 10), Block::AIR.default_state.id);
        assert_eq!(
            decorate_at(0, 0, 12, 70, 12),
            Block::AIR.default_state.id,
            "player-placed leftover must be aired"
        );
        let blue = Block::from_name("blue_wool").unwrap().default_state.id;
        assert_eq!(
            decorate_at(2, 2, 40, 71, 40),
            blue,
            "new map blocks must still stamp"
        );
    }

    #[test]
    fn decorator_stamps_map_blocks_into_void_chunk() {
        let mut arena = Arena::new(FxHashMap::default(), 0);
        arena.insert_original((4, 80, 4), BwBlock::Wool(TeamColor::Red));
        publish_stamp(&arena);
        let generator = void_generator(Seed(1));
        let mut chunk = ProtoChunk::new(0, 0, generator.as_ref());
        let WorldGenerator::Flat(flat) = generator.as_ref() else {
            panic!("expected flat");
        };
        flat.step_to_biomes(&mut chunk);
        flat.step_to_noise(&mut chunk);
        let mut ctx = ChunkDecorationContext::new(&mut chunk, 1);
        ArenaDecorator.decorate(&mut ctx);
        let wool = Block::from_name("red_wool").unwrap().default_state.id;
        assert_eq!(chunk.get_block_state(&Vector3::new(4, 80, 4)), wool);
        assert_eq!(
            chunk.get_block_state(&Vector3::new(8, 64, 8)),
            Block::AIR.default_state.id
        );
    }

    #[test]
    fn spawn_pad_keeps_carpet_171() {
        let mut map = MapConfig::builtin();
        map.red.spawn = crate::map::Vec3::new(0.5, 66.0, 67.5);
        let carpet = BwBlock::Map(
            Block::from_name("red_carpet")
                .expect("red_carpet")
                .default_state
                .id
                .as_u16(),
        );
        let mut blocks = FxHashMap::default();
        blocks.insert((0, 65, 67), BwBlock::Wool(crate::team::TeamColor::Red));
        blocks.insert((0, 66, 67), carpet);
        let mut arena = Arena::new(blocks, 40);
        ensure_spawn_footing(&mut arena, &map);
        assert_eq!(
            arena.get((0, 66, 67)),
            carpet,
            "exact spawn must not carve 1.8 carpet into air"
        );
        assert!(is_safe_standing(&arena, 0, 66, 67));
    }

    #[test]
    fn builtin_spawns_have_solid_footing_and_two_air() {
        let (map, mut arena) = map::builtin_map("live");
        ensure_spawn_footing(&mut arena, &map);
        assert!(spawn_footing_ok(&arena, &map));
        let lobby = safe_spawn(&arena, map.lobby);
        assert!(is_safe_standing(
            &arena,
            lobby.x.floor() as i32,
            lobby.y.floor() as i32,
            lobby.z.floor() as i32
        ));
    }

    #[test]
    fn empty_lobby_gets_glass_platform() {
        let mut map = MapConfig::builtin();
        map.lobby = Vec3::new(12.5, 100.0, -7.5);
        let mut arena = Arena::new(FxHashMap::default(), 0);
        ensure_spawn_footing(&mut arena, &map);
        let feet = map.lobby.block();
        assert!(arena.solid((feet.0, feet.1 - 1, feet.2)));
        assert!(!arena.solid(feet));
        assert!(!arena.solid((feet.0, feet.1 + 1, feet.2)));
        assert!(spawn_footing_ok(&arena, &map));
    }

    #[test]
    fn waiting_lobby_is_enclosed_in_barrier() {
        let mut map = MapConfig::builtin();
        map.lobby = Vec3::new(0.5, 100.0, 0.5);
        let mut arena = Arena::new(FxHashMap::default(), 0);
        ensure_spawn_footing(&mut arena, &map);
        assert!(
            lobby_cage_closed(&arena, &map),
            "waiting lobby must have a 3-tall barrier wall and ceiling"
        );
        let y = map.lobby.y;
        let mut x = map.lobby.x;
        let z = map.lobby.z;
        let mut hit = false;
        for _ in 0..40 {
            x += 0.25;
            if crate::ai::aabb_blocked(&arena, x, y, z) {
                hit = true;
                break;
            }
        }
        assert!(hit, "walking off the pad should hit the barrier wall");
        assert!(
            (x - map.lobby.x).abs() <= f64::from(LOBBY_PAD_RADIUS) + 0.6,
            "barrier should stop the player on the pad rim, x={x}"
        );
        clear_lobby_cage(&mut arena, &map);
        assert!(
            !lobby_cage_closed(&arena, &map),
            "cage in the play volume is cleared on start"
        );
    }

    #[test]
    fn lobby_cage_does_not_carve_center_tower() {
        let mut map = MapConfig::builtin();
        map.lobby = Vec3::new(0.5, 88.0, 0.5);
        let mut blocks = FxHashMap::default();
        for y in 59..=100 {
            blocks.insert((0, y, 0), BwBlock::Sandstone);
            blocks.insert((3, y, 0), BwBlock::Sandstone);
        }
        let mut arena = Arena::new(blocks, 0);
        stamp_lobby_cage(&mut arena, &map);
        assert_eq!(arena.get((0, 88, 0)), BwBlock::Sandstone);
        assert_eq!(arena.get((3, 88, 0)), BwBlock::Sandstone);
        clear_lobby_cage(&mut arena, &map);
        assert_eq!(arena.get((0, 88, 0)), BwBlock::Sandstone);
        assert_eq!(arena.get((3, 88, 0)), BwBlock::Sandstone);
    }

    #[test]
    fn anvil_map_blocks_and_spawns_are_safe() {
        let dir = Path::new("/tmp/bedwars-maps");
        if !dir.join("dreamgrove/region").is_dir() {
            return;
        }
        let (map, mut arena) = map::resolve_map("dreamgrove", dir);
        assert!(
            arena.live.len() > 1_000,
            "Anvil stamp should place real map blocks, got {}",
            arena.live.len()
        );
        ensure_spawn_footing(&mut arena, &map);
        assert!(
            spawn_footing_ok(&arena, &map),
            "lobby and team spawns need solid + 2 air"
        );
        let sample = arena
            .live
            .iter()
            .find(|(_, b)| !b.is_air())
            .map(|(p, b)| (*p, *b));
        let (pos, block) = sample.expect("map should contain solid blocks");
        assert_ne!(block_state_id(block), Block::AIR.default_state.id);
        assert!(pos.1 > arena.void_y);
    }

    #[test]
    fn same_pos_treats_sub_block_jitter_as_already_there() {
        let a = Vector3::new(0.5, 95.0, 0.5);
        assert!(same_pos(a, Vector3::new(0.5, 95.0, 0.5)));
        assert!(same_pos(a, Vector3::new(0.52, 95.01, 0.49)));
        assert!(!same_pos(a, Vector3::new(0.5, 73.0, 75.5)));
    }
}
