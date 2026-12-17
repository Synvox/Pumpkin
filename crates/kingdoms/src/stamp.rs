//! Per-column stamping. Each chunk writes only its own columns.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use pumpkin_data::Block;
use pumpkin_data::BlockState;
use pumpkin_data::BlockStateId;
use pumpkin_data::biome::Biome;
use pumpkin_data::block_properties::{
    HorizontalFacing, LanternLikeProperties, WallTorchLikeProperties, WheatLikeProperties,
};
use pumpkin_util::math::position::BlockPos;
use pumpkin_world::generation::hooks::ChunkDecorationContext;
use pumpkin_world::generation::structure::structures::HeightSampler;

use crate::buildings::{BuildingKind, HouseRoofKind, Lot};
use crate::castle::{RoofKind, TowerShape, TowerSpec};
use crate::cells::CellKind;
use crate::geom::{Dir, Rect, bresenham, dist2_to_segment, isqrt};
use crate::height::{MAX_CUT_FILL, MAX_LOT_RELIEF};
use crate::interior;
use crate::palette::{Palette, PaletteKind, stair_state};
use crate::plan::TownPlan;
use crate::wfc::{ModuleRole, RoofPiece, WfcArchetype};

/// Distinctive well-floor block used by tests and `/locatetown` checks.
pub const MARKER_FLOOR: &Block = &Block::MOSSY_COBBLESTONE;

/// Visible stone plinth above grade. Taller posts were flattening hillsides.
const MAX_FOUNDATION: i32 = 3;
const MAX_CUT: i32 = 3;
/// Living-deck floor above sea so 3–4 mangrove posts show above the waterline.
pub(crate) const STILT_FLOOR_ABOVE_SEA: i32 = 6;
const SHIPYARD_CRANE_MAST: i32 = 12;
const SHIPYARD_CRANE_JIB_BASE: i32 = 5;

/// Destination for town blocks. Chunk decoration and the offline renderer both
/// implement this so a column is produced the same way either path.
pub trait BlockSink {
    /// Writes `state` at world `(x, y, z)`.
    fn put(&mut self, x: i32, y: i32, z: i32, state: &BlockState);
    /// Lowest writable Y.
    fn floor_min(&self) -> i32;
    /// Existing block, when the sink can read (chunks and volumes).
    fn get(&self, x: i32, y: i32, z: i32) -> Option<&'static BlockState> {
        let _ = (x, y, z);
        None
    }
}

impl BlockSink for ChunkDecorationContext<'_> {
    fn put(&mut self, x: i32, y: i32, z: i32, state: &BlockState) {
        self.set_block_state(x, y, z, state);
    }

    fn floor_min(&self) -> i32 {
        self.min_y()
    }

    fn get(&self, x: i32, y: i32, z: i32) -> Option<&'static BlockState> {
        Some(BlockState::from_id(self.get_block_state(x, y, z)))
    }
}

/// Writes town blocks for columns owned by `ctx`'s center chunk.
pub fn stamp_plan_in_chunk(ctx: &mut ChunkDecorationContext<'_>, plan: &TownPlan) {
    let cx = ctx.chunk_x();
    let cz = ctx.chunk_z();
    let min_x = cx * 16;
    let min_z = cz * 16;
    for z in min_z..min_z + 16 {
        for x in min_x..min_x + 16 {
            if !plan.bounds.contains(x, z) && !plan.border_roads.contains_key(&(x, z)) {
                if plan.strips_trees(x, z) {
                    let surface = ctx.surface_height_exclusive(x, z);
                    strip_feature_vegetation(ctx, plan, x, z, surface);
                }
                continue;
            }
            let surface = ctx.surface_height_exclusive(x, z);
            let biome = ctx.get_biome(x, surface, z);
            stamp_column(ctx, plan, x, z, surface, Some(biome));
            strip_feature_vegetation(ctx, plan, x, z, surface);
        }
    }
}

/// Features can hang leaves into a column after the surface snapshot. Air out
/// leftover vanilla trees on tree-strip columns that are not planned timber.
fn strip_feature_vegetation(
    ctx: &mut ChunkDecorationContext<'_>,
    plan: &TownPlan,
    x: i32,
    z: i32,
    surface: i32,
) {
    let kind = column_kind(plan, x, z);
    let wet_use = matches!(
        kind,
        CellKind::Harbor
            | CellKind::Dock
            | CellKind::Ship
            | CellKind::Boat
            | CellKind::Breakwater
            | CellKind::Lighthouse
            | CellKind::Bridge
            | CellKind::MillRace
            | CellKind::Sluice
            | CellKind::WaterWheel
            | CellKind::Shrine
            | CellKind::FieldWall
            | CellKind::Ford
            | CellKind::Weir
    );
    let flowing = !plan.heights.is_dry(x, z);
    if !plan.strips_trees(x, z) && !wet_use && !flowing {
        return;
    }
    let planned = plan.heights.height(x, z).max(plan.heights.sea_level);
    // Fancy oak / 2×2 spruce hang side logs well above ground on neighbour
    // columns, where `surface` is dirt not canopy. Match TREE_STRIP height.
    let top = surface.max(planned) + 32;
    let dirt = snap_through_canopy(ctx, x, surface - 1, z, planned.saturating_sub(1));
    // Snap can stop on a tall canopy. Always also strip from the planner
    // grade so leftover trunks on Farm / Road / TownWall are aired.
    let grade_from = planned.saturating_sub(4);
    if plan.strips_trees(x, z) && keeps_planned_timber(kind) {
        let ruin_yard = plan.scene_at(x, z).is_some_and(|scene| {
            matches!(
                scene.kind,
                crate::scenes::SceneKind::CastleRuin
                    | crate::scenes::SceneKind::RuinedAbbey
                    | crate::scenes::SceneKind::RuinedCastle
                    | crate::scenes::SceneKind::PillagerStronghold
            )
        });
        let open_camp = plan.scene_at(x, z).is_some_and(|scene| {
            matches!(
                scene.kind,
                crate::scenes::SceneKind::BanditHideout | crate::scenes::SceneKind::BanditWarCamp
            )
        });
        if !matches!(kind, CellKind::Green | CellKind::Orchard | CellKind::Ruin) {
            return;
        }
        // Garden / orchard / palm timber is at most 6. Ruin shells are stone;
        // leftover Features oaks on the broken curtain still need airing.
        // Bandit open grass must stay grass, not a Features thicket.
        let from = if kind == CellKind::Ruin || ruin_yard || open_camp {
            (dirt + 1).min(grade_from)
        } else {
            (dirt + 7).min(planned + 7)
        };
        let air = Block::AIR.default_state;
        for y in from..=top {
            let id = Block::from_state_id(ctx.get_block_state(x, y, z)).id;
            if is_vanilla_tree_part(id) || is_scatter_plant(id) {
                ctx.set_block_state(x, y, z, air);
            }
        }
        return;
    }
    let air = Block::AIR.default_state;
    for y in (dirt + 1).min(grade_from)..=top {
        let id = Block::from_state_id(ctx.get_block_state(x, y, z)).id;
        if (wet_use || flowing) && !plan.strips_trees(x, z) {
            if id == Block::LILY_PAD.id {
                ctx.set_block_state(x, y, z, air);
            }
            continue;
        }
        if is_vanilla_tree_part(id) || is_scatter_plant(id) {
            ctx.set_block_state(x, y, z, air);
        }
    }
}

pub(crate) fn keeps_planned_timber(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Building
            | CellKind::Ship
            | CellKind::Boat
            | CellKind::Crane
            | CellKind::Dock
            | CellKind::Boardwalk
            | CellKind::MineHead
            | CellKind::MineAdit
            | CellKind::MineRail
            | CellKind::Palisade
            | CellKind::PalisadeWalk
            | CellKind::PalisadeGate
            | CellKind::WindSail
            | CellKind::WatchPost
            | CellKind::Orchard
            | CellKind::Grave
            | CellKind::Lychgate
            | CellKind::Arcade
            | CellKind::Hedge
            | CellKind::Tent
            | CellKind::WarTent
            | CellKind::SiegeTreb
            | CellKind::SiegeRam
            | CellKind::SiegeLadder
            | CellKind::Burnt
            | CellKind::Eave
            | CellKind::WaterWheel
            | CellKind::Sluice
            | CellKind::Vine
            | CellKind::Shrine
            | CellKind::FieldWall
            | CellKind::Green
            | CellKind::Gallows
            | CellKind::StandingStone
            | CellKind::LootPile
            | CellKind::Wagon
            | CellKind::Beacon
            | CellKind::Weir
            | CellKind::HerbGarden
            | CellKind::Maypole
            | CellKind::MarketCross
            | CellKind::Pillory
            | CellKind::Ropewalk
            | CellKind::Slipway
            | CellKind::Sawpit
    )
}

pub(crate) fn is_vanilla_tree_part(id: pumpkin_data::BlockId) -> bool {
    id == Block::OAK_LEAVES.id
        || id == Block::SPRUCE_LEAVES.id
        || id == Block::BIRCH_LEAVES.id
        || id == Block::JUNGLE_LEAVES.id
        || id == Block::ACACIA_LEAVES.id
        || id == Block::DARK_OAK_LEAVES.id
        || id == Block::CHERRY_LEAVES.id
        || id == Block::MANGROVE_LEAVES.id
        || id == Block::AZALEA_LEAVES.id
        || id == Block::FLOWERING_AZALEA_LEAVES.id
        || id == Block::OAK_LOG.id
        || id == Block::SPRUCE_LOG.id
        || id == Block::BIRCH_LOG.id
        || id == Block::JUNGLE_LOG.id
        || id == Block::ACACIA_LOG.id
        || id == Block::DARK_OAK_LOG.id
        || id == Block::CHERRY_LOG.id
        || id == Block::MANGROVE_LOG.id
        || id == Block::MANGROVE_WOOD.id
        || id == Block::STRIPPED_MANGROVE_LOG.id
        || id == Block::STRIPPED_MANGROVE_WOOD.id
        || id == Block::OAK_SAPLING.id
        || id == Block::BIRCH_SAPLING.id
        || id == Block::SPRUCE_SAPLING.id
        || id == Block::PALE_OAK_LEAVES.id
        || id == Block::PALE_OAK_LOG.id
        || id == Block::PALE_OAK_SAPLING.id
        || id == Block::LILY_PAD.id
        || id == Block::MANGROVE_PROPAGULE.id
        || id == Block::VINE.id
        || id == Block::MOSS_CARPET.id
        || id == Block::PALE_MOSS_CARPET.id
        || id == Block::SEAGRASS.id
        || id == Block::TALL_SEAGRASS.id
        || id == Block::KELP.id
        || id == Block::KELP_PLANT.id
        || id == Block::BEE_NEST.id
        || id == Block::BEEHIVE.id
        || id == Block::COCOA.id
        || id == Block::BAMBOO.id
        || id == Block::CAVE_VINES.id
        || id == Block::CAVE_VINES_PLANT.id
        || id == Block::PALE_HANGING_MOSS.id
        || id == Block::HANGING_ROOTS.id
}

fn is_scatter_plant(id: pumpkin_data::BlockId) -> bool {
    id == Block::BROWN_MUSHROOM.id
        || id == Block::RED_MUSHROOM.id
        || id == Block::SHORT_GRASS.id
        || id == Block::TALL_GRASS.id
        || id == Block::FERN.id
        || id == Block::LARGE_FERN.id
        || id == Block::DEAD_BUSH.id
        || id == Block::SWEET_BERRY_BUSH.id
        || id == Block::PINK_PETALS.id
        || id == Block::WILDFLOWERS.id
        || id == Block::DANDELION.id
        || id == Block::POPPY.id
        || id == Block::BLUE_ORCHID.id
        || id == Block::ALLIUM.id
        || id == Block::AZURE_BLUET.id
        || id == Block::RED_TULIP.id
        || id == Block::ORANGE_TULIP.id
        || id == Block::WHITE_TULIP.id
        || id == Block::PINK_TULIP.id
        || id == Block::OXEYE_DAISY.id
        || id == Block::CORNFLOWER.id
        || id == Block::LILY_OF_THE_VALLEY.id
        || id == Block::TORCHFLOWER.id
        || id == Block::SUNFLOWER.id
        || id == Block::LILAC.id
        || id == Block::ROSE_BUSH.id
        || id == Block::PEONY.id
        || id == Block::WITHER_ROSE.id
        || id == Block::SNOW.id
}

/// Places one planned column into `sink`.
pub fn stamp_column(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    z: i32,
    surface: i32,
    biome: Option<&Biome>,
) {
    let kind = column_kind(plan, x, z);
    let palette = Palette::new(plan.palette);
    let mut ground = surface - 1;
    if ground <= sink.floor_min() + 2 {
        return;
    }
    let sea = plan.heights.sea_level;
    // Features trees make `surface` the canopy. Find the real dirt/mud and
    // never lower it to the interpolated planner sea (that cut mangrove
    // hummocks and buried walls in caves).
    let canopy = ground;
    let planned = plan.heights.height(x, z).max(sea);
    let fallback = (planned - 1).max(sink.floor_min() + 3);
    ground = snap_through_canopy(sink, x, canopy, z, fallback);
    if plan.strips_trees(x, z) {
        let top = canopy.max(planned);
        let desert = plan.palette == PaletteKind::Sandstone
            || biome.is_some_and(|b| PaletteKind::from_biome(b) == PaletteKind::Sandstone);
        let tree_from = ground.min(planned).max(sink.floor_min() + 4);
        strip_tree_column(sink, x, tree_from, top.max(sea) + 56, z);
        if desert {
            clear_above(sink, x, ground + 1, ground + 8, z);
        } else if ground < sea && stilt_keeps_water(plan, kind) {
            clear_above(sink, x, sea + 1, top.max(sea) + 24, z);
            for y in ground + 1..=sea {
                sink.put(x, y, z, Block::WATER.default_state);
            }
        }
        // Trunks are now air, so a walk from the canopy would abort to the
        // planner and lift the floor back into the leaves. Keep the first snap.
        ground = snap_through_canopy(sink, x, canopy, z, ground);
    }
    if kind == CellKind::Building {
        ground = snap_past_constructed_plinth(sink, x, ground, z, ground);
    }
    let natural = ground;
    let actually_wet = natural < sea;
    if kind == CellKind::Building && !stilt_keeps_water(plan, kind) && ground < sea + 1 {
        raise_out_of_water(sink, x, ground, z, sea, &palette);
        ground = sea + 1;
    }
    let floor = live_terrace_floor(ground);
    if occupy_raises(kind) {
        // Stilt houses skipped this clear, so a neighbour eave stamped on an
        // earlier column stayed as a floating roof stair (seed 11 taverns).
        // Only air above the water or the snapped dirt, never the hillside.
        let (from, cap) = if stilt_keeps_water(plan, kind) {
            if ground < sea {
                (sea + 1, canopy.max(sea) + 40)
            } else {
                (ground + 1, canopy.max(ground) + 40)
            }
        } else {
            let cap = if is_cathedral_mass(kind) || kind == CellKind::CathedralButtress {
                ground + 56
            } else if kind == CellKind::WindSail {
                ground + 36
            } else if matches!(
                kind,
                CellKind::MineHead
                    | CellKind::MineRail
                    | CellKind::MineSpoil
                    | CellKind::MineAdit
                    | CellKind::Ruin
                    | CellKind::Burnt
                    | CellKind::TourneyList
                    | CellKind::TourneyStand
                    | CellKind::Quay
                    | CellKind::Crane
                    | CellKind::Breakwater
                    | CellKind::SiegeTrench
                    | CellKind::CityDitch
            ) || plan.strips_trees(x, z)
            {
                ground + 40
            } else {
                ground + 28
            };
            (ground + 1, cap)
        };
        clear_above(sink, x, from, cap, z);
    }
    if matches!(
        kind,
        CellKind::Harbor
            | CellKind::Dock
            | CellKind::Ship
            | CellKind::Boat
            | CellKind::Breakwater
            | CellKind::Lighthouse
            | CellKind::Bridge
            | CellKind::MillRace
            | CellKind::Sluice
            | CellKind::WaterWheel
            | CellKind::Ford
            | CellKind::Weir
    ) {
        if actually_wet {
            clear_above(sink, x, sea + 1, sea.max(ground) + 24, z);
        } else {
            clear_above(sink, x, ground + 1, ground + 24, z);
        }
    }
    // Hall, kitchen, chapel, and curtain towers fill after keep masses and
    // overwrite occupancy. Stamp the keep anyway so the spire's near faces
    // are not replaced by a lower L-roof (harbour great-keep SE V).
    let kind = if plan.castle.keep_mass_at(x, z).is_some()
        && matches!(
            kind,
            CellKind::CastleWall
                | CellKind::CastleInnerWall
                | CellKind::CastleTower
                | CellKind::CastleHall
                | CellKind::CastleChapel
                | CellKind::CastleKitchen
                | CellKind::CastleStables
                | CellKind::CastleBarracks
        ) {
        CellKind::CastleKeep
    } else {
        kind
    };
    match kind {
        CellKind::Empty => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
        }
        CellKind::Road => place_road(sink, plan, x, ground, z, &palette, None),
        CellKind::BarnYard => place_forge_yard(sink, x, ground, z, &palette),
        CellKind::RoadStairN => {
            place_road(sink, plan, x, ground, z, &palette, Some(Dir::North));
        }
        CellKind::RoadStairS => {
            place_road(sink, plan, x, ground, z, &palette, Some(Dir::South));
        }
        CellKind::RoadStairE => {
            place_road(sink, plan, x, ground, z, &palette, Some(Dir::East));
        }
        CellKind::RoadStairW => {
            place_road(sink, plan, x, ground, z, &palette, Some(Dir::West));
        }
        CellKind::Market => place_market(sink, x, ground, z, &palette),
        CellKind::Plaza => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
            place_plaza(sink, plan, x, ground, z, &palette);
        }
        CellKind::Fountain => place_fountain(sink, plan, x, ground, z, &palette),
        CellKind::Farm | CellKind::FarmEdge
            if plan.has_scene(x, z, crate::scenes::SceneKind::RuinedCastle) =>
        {
            place_ruined_castle_yard(sink, plan, x, ground, z, &palette);
        }
        CellKind::Farm => place_farm(sink, plan, x, ground, z, false),
        CellKind::FarmEdge => place_farm(sink, plan, x, ground, z, true),
        CellKind::Orchard => place_orchard(sink, plan, x, ground, z, &palette),
        CellKind::Vine if plan.has_scene(x, z, crate::scenes::SceneKind::RuinedCastle) => {
            place_ruined_castle_yard(sink, plan, x, ground, z, &palette);
        }
        CellKind::Vine => place_vine(sink, plan, x, ground, z, &palette),
        CellKind::Pasture => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
            place_pasture(sink, plan, x, ground, z, &palette);
        }
        CellKind::Grave => place_grave(sink, x, ground, z, &palette),
        CellKind::Palisade => place_palisade(sink, plan, x, ground, z, &palette),
        CellKind::PalisadeWalk => place_palisade_walk(sink, plan, x, ground, z, &palette),
        CellKind::Tent => place_tent(sink, plan, x, ground, z, &palette),
        CellKind::CampCourt => place_camp_court(sink, plan, x, ground, z, &palette),
        CellKind::Ruin => match plan.scene_at(x, z).map(|s| s.kind) {
            Some(crate::scenes::SceneKind::RuinedAbbey) => {
                place_abbey_ruin(sink, plan, x, ground, z, &palette);
            }
            Some(crate::scenes::SceneKind::CastleRuin) => {
                place_castle_ruin_mass(sink, plan, x, ground, z, &palette);
            }
            Some(crate::scenes::SceneKind::RuinedCastle) => {
                place_ruined_castle_mass(sink, plan, x, ground, z, &palette);
            }
            _ => place_ruin(sink, plan, x, ground, z, &palette),
        },
        CellKind::WatchPost => {
            if plan.has_scene(x, z, crate::scenes::SceneKind::HermitTower) {
                place_hermit_tower(sink, plan, x, floor, ground, z, &palette);
            } else {
                match plan.scene_at(x, z).map(|s| s.kind) {
                    Some(
                        crate::scenes::SceneKind::BanditHideout
                        | crate::scenes::SceneKind::BanditWarCamp,
                    ) => {
                        place_bandit_lookout(sink, plan, x, floor, ground, z, &palette);
                    }
                    Some(crate::scenes::SceneKind::PillagerStronghold) => {
                        place_stronghold_watch_post(sink, plan, x, floor, ground, z, &palette);
                    }
                    _ if plan.has_scene(x, z, crate::scenes::SceneKind::Manor) => {
                        place_motte_bank(sink, plan, x, ground, z, &palette);
                    }
                    _ => place_watch_post(sink, x, floor, ground, z, &palette),
                }
            }
        }
        CellKind::Well => {
            if plan.has_scene(x, z, crate::scenes::SceneKind::RuinedCastle) {
                place_cracked_well(sink, plan, x, ground, z, &palette);
            } else {
                place_well(sink, plan, x, ground, z, &palette);
            }
        }
        CellKind::TownWall => {
            let wall_floor = grade_follow(ground, plan.heights.sea_level);
            if in_frontier(plan, x, z) {
                place_scarred_curtain(sink, plan, x, wall_floor, ground, z, &palette);
            } else {
                let city = in_cathedral_city(plan, x, z);
                let height = if plan.walled_city {
                    10
                } else if city {
                    8
                } else {
                    6
                };
                place_curtain(
                    sink, plan, x, wall_floor, ground, z, &palette, height, false,
                );
            }
        }
        CellKind::TownTower => {
            let tower_floor = grade_follow(ground, plan.heights.sea_level);
            if in_frontier(plan, x, z) {
                place_collapsed_tower(sink, plan, x, tower_floor, ground, z, &palette);
            } else if in_caravanserai(plan, x, z) {
                place_minaret(sink, plan, x, tower_floor, ground, z, &palette);
            } else if plan.walled_city || in_cathedral_city(plan, x, z) {
                place_round_city_tower(sink, plan, x, tower_floor, ground, z, &palette);
            } else {
                place_tower(sink, plan, x, tower_floor, ground, z, &palette, 5, 14);
            }
        }
        CellKind::TownGate => {
            let city = in_cathedral_city(plan, x, z);
            let height = if plan.walled_city {
                12
            } else if city {
                10
            } else {
                8
            };
            place_gate(
                sink,
                plan,
                x,
                grade_follow(ground, plan.heights.sea_level),
                ground,
                z,
                &palette,
                height,
            );
        }
        CellKind::Building => {
            if let Some(lot) = plan.lots.iter().find(|l| l.id == plan.occ.lot(x, z)) {
                place_building(sink, plan, lot, x, ground, z, &palette);
            }
        }
        CellKind::CastleWall => place_curtain(
            sink,
            plan,
            x,
            grade_follow(ground, plan.heights.sea_level),
            ground,
            z,
            &palette,
            plan.castle.outer_ring.height,
            true,
        ),
        CellKind::CastleInnerWall => place_curtain(
            sink,
            plan,
            x,
            grade_follow(ground, plan.heights.sea_level),
            ground,
            z,
            &palette,
            plan.castle.inner_ring.height,
            true,
        ),
        CellKind::CastleTower => {
            if let Some(spec) = plan.castle.tower_at(x, z) {
                place_shaped_tower(sink, plan, spec, x, ground, z, &palette);
            } else {
                let blob = blob_of(plan, x, z, CellKind::CastleTower);
                place_tower(
                    sink,
                    plan,
                    x,
                    ridge_floor(plan, blob),
                    ground,
                    z,
                    &palette,
                    7,
                    18,
                );
            }
        }
        CellKind::CastleGate => {
            place_gatehouse(
                sink,
                plan,
                x,
                grade_follow(ground, plan.heights.sea_level),
                ground,
                z,
                &palette,
            );
        }
        CellKind::CastleBarbican => {
            place_barbican(
                sink,
                plan,
                x,
                ridge_floor(plan, plan.castle.barbican),
                ground,
                z,
                &palette,
            );
        }
        CellKind::CastleKeep => place_keep(sink, plan, x, floor, ground, z, &palette),
        CellKind::CastleHall => place_hall(sink, plan, x, floor, ground, z, &palette),
        CellKind::CastleChapel => place_chapel(sink, plan, x, floor, ground, z, &palette),
        CellKind::CastleStables => {
            place_stables(sink, plan.castle.stables, x, floor, ground, z, &palette);
        }
        CellKind::CastleBarracks => {
            place_gabled(
                sink,
                plan.castle.barracks,
                x,
                floor,
                ground,
                z,
                &palette,
                6,
                true,
            );
            let (roof_y, _) = gable_roof_y(plan.castle.barracks, x, z, floor + 6, 1);
            interior::furnish_barracks(sink, plan.castle.barracks, x, floor, z, roof_y, &palette);
        }
        CellKind::CastleKitchen => {
            place_gabled(
                sink,
                plan.castle.kitchen,
                x,
                floor,
                ground,
                z,
                &palette,
                5,
                false,
            );
            let (roof_y, _) = gable_roof_y(plan.castle.kitchen, x, z, floor + 5, 1);
            interior::furnish_kitchen(sink, plan.castle.kitchen, x, floor, z, roof_y, &palette);
        }
        CellKind::CastleCourt => place_court(sink, x, ground, z, &palette),
        CellKind::CastleMoat => place_moat(sink, plan, x, ground, z),
        CellKind::Green => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
            place_green(sink, plan, x, ground, z, &palette);
        }
        CellKind::Eave => place_eave(sink, plan, x, floor, ground, z, &palette),
        CellKind::Hedge => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
            sink.put(x, ground, z, palette.grass);
            sink.put(x, ground + 1, z, palette.leaves);
            sink.put(x, ground + 2, z, palette.leaves);
        }
        CellKind::Harbor => place_harbor(sink, plan, x, ground, z, plan.heights.sea_level),
        CellKind::Dock => {
            if plan.has_scene(x, z, crate::scenes::SceneKind::Shipyard) {
                place_shipyard_pier(sink, plan, x, ground, z, plan.heights.sea_level, &palette);
            } else {
                place_dock(sink, x, ground, z, plan.heights.sea_level, &palette);
            }
        }
        CellKind::Boardwalk => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
            place_boardwalk(sink, plan, x, ground, z, plan.heights.sea_level, &palette);
        }
        CellKind::Bridge => {
            place_bridge(sink, plan, x, ground, z, plan.heights.sea_level, &palette);
        }
        CellKind::WarTent => {
            if plan
                .scene_at(x, z)
                .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::Tourney)
            {
                place_tourney_armoury(sink, plan, x, ground, z, &palette);
            } else {
                place_ridge_tent(sink, plan, x, ground, z, &palette, true);
            }
        }
        CellKind::Cage => place_cage(sink, plan, x, ground, z, &palette),
        CellKind::PalisadeGate => place_palisade_gate(sink, plan, x, ground, z, &palette),
        CellKind::SiegeTreb => place_trebuchet(sink, plan, x, ground, z, &palette),
        CellKind::SiegeRam => place_ram(sink, plan, x, ground, z, &palette),
        CellKind::SiegeLadder => place_siege_ladder(sink, x, ground, z, &palette),
        CellKind::WindSail => place_wind_sail(sink, plan, x, ground, z, &palette),
        CellKind::Arcade => {
            if plan
                .scene_at(x, z)
                .is_some_and(|s| s.kind == crate::scenes::SceneKind::RuinedAbbey)
            {
                place_abbey_arcade(sink, x, ground, z, &palette);
            } else {
                place_arcade(sink, plan, x, ground, z, &palette);
            }
        }
        CellKind::Lychgate => place_lychgate(sink, plan, x, ground, z, &palette),
        CellKind::FortressWall => {
            place_curtain(
                sink,
                plan,
                x,
                grade_follow(ground, plan.heights.sea_level),
                ground,
                z,
                &palette,
                10,
                true,
            );
        }
        CellKind::FortressKeep => {
            place_fortress_keep(sink, plan, x, floor, ground, z, &palette);
        }
        CellKind::FortressTower => {
            place_fortress_tower(
                sink,
                plan,
                x,
                grade_follow(ground, plan.heights.sea_level),
                ground,
                z,
                &palette,
            );
        }
        CellKind::FortressCourt => {
            place_fortress_court(sink, plan, x, ground, z, &palette);
        }
        CellKind::FortressGate => {
            place_fortress_gatehouse(
                sink,
                plan,
                x,
                grade_follow(ground, plan.heights.sea_level),
                ground,
                z,
                &palette,
            );
        }
        CellKind::FortressHall => {
            place_fortress_room(
                sink,
                plan,
                x,
                ground,
                z,
                &palette,
                CellKind::FortressHall,
                10,
            );
        }
        CellKind::FortressChapel => {
            place_fortress_room(
                sink,
                plan,
                x,
                ground,
                z,
                &palette,
                CellKind::FortressChapel,
                8,
            );
        }
        CellKind::FortressKitchen => {
            place_fortress_room(
                sink,
                plan,
                x,
                ground,
                z,
                &palette,
                CellKind::FortressKitchen,
                6,
            );
        }
        CellKind::FortressBarracks => {
            place_fortress_room(
                sink,
                plan,
                x,
                ground,
                z,
                &palette,
                CellKind::FortressBarracks,
                7,
            );
        }
        CellKind::FortressArmoury => {
            place_fortress_room(
                sink,
                plan,
                x,
                ground,
                z,
                &palette,
                CellKind::FortressArmoury,
                7,
            );
        }
        CellKind::FortressBarbican => {
            let blob = blob_of(plan, x, z, CellKind::FortressBarbican);
            place_fortress_barbican(sink, plan, x, ridge_floor(plan, blob), ground, z, &palette);
        }
        CellKind::CathedralNave
        | CellKind::CathedralTransept
        | CellKind::CathedralChoir
        | CellKind::CathedralTower => {
            place_church_mass(sink, plan, x, floor, ground, z, &palette, kind);
        }
        CellKind::CathedralButtress => {
            place_flying_buttress(sink, plan, x, floor, ground, z, &palette);
        }
        CellKind::MineHead => place_mine_head(sink, plan, x, ground, z, &palette),
        CellKind::MineRail => place_mine_rail(sink, x, ground, z, &palette),
        CellKind::MineSpoil => place_mine_spoil(sink, plan, x, ground, z, &palette),
        CellKind::MineAdit => place_mine_adit(sink, plan, x, ground, z, &palette),
        CellKind::Ship => place_ship(sink, plan, x, ground, z, &palette),
        CellKind::Boat => place_fishing_boat(sink, plan, x, ground, z, &palette),
        CellKind::Quay => place_quay(sink, x, ground, z, plan.heights.sea_level, &palette),
        CellKind::Crane => place_crane(sink, plan, x, ground, z, plan.heights.sea_level, &palette),
        CellKind::TourneyList => place_tourney_list(sink, plan, x, ground, z, &palette),
        CellKind::TourneyStand => place_tourney_stand(sink, plan, x, ground, z, &palette),
        CellKind::Burnt => place_burnt(sink, plan, x, ground, z, &palette),
        CellKind::Breakwater => {
            place_breakwater(sink, x, ground, z, plan.heights.sea_level, &palette);
        }
        CellKind::SiegeTrench => {
            if plan.scenes.iter().any(|scene| {
                matches!(
                    scene.kind,
                    crate::scenes::SceneKind::BanditHideout
                        | crate::scenes::SceneKind::BanditWarCamp
                ) && scene.rect.contains(x, z)
            }) {
                place_bandit_ravine(sink, plan, x, ground, z, &palette);
            } else {
                place_siege_trench(sink, x, ground, z, &palette);
            }
        }
        CellKind::WaterWheel => place_water_wheel(sink, plan, x, ground, z, &palette),
        CellKind::MillRace => {
            place_mill_race(sink, plan, x, ground, z, plan.heights.sea_level, &palette);
        }
        CellKind::Sluice => {
            place_sluice(sink, plan, x, ground, z, plan.heights.sea_level, &palette);
        }
        CellKind::Retaining if plan.has_scene(x, z, crate::scenes::SceneKind::RuinedCastle) => {
            place_ruined_castle_yard(sink, plan, x, ground, z, &palette);
        }
        CellKind::Retaining => place_retaining(sink, plan, x, ground, z, &palette),
        CellKind::Lighthouse => {
            place_lighthouse(sink, plan, x, ground, z, plan.heights.sea_level, &palette);
        }
        CellKind::Shrine => place_shrine(sink, plan, x, ground, z, &palette),
        CellKind::FieldWall => {
            strip_open_ground_clutter(
                sink,
                x,
                if actually_wet { sea + 1 } else { ground + 1 },
                canopy.max(ground).max(sea) + 24,
                z,
            );
            place_field_wall(sink, plan, x, ground, z, &palette);
        }
        CellKind::FlagPlinth => place_flag_plinth(sink, plan, x, ground, z),
        CellKind::CityDitch => place_city_ditch(sink, plan, x, ground, z, &palette),
        CellKind::StandingStone => place_standing_stone(sink, plan, x, ground, z, &palette),
        CellKind::Gallows => place_gallows(sink, plan, x, ground, z, &palette),
        CellKind::LootPile => place_loot_pile(sink, x, ground, z, &palette),
        CellKind::Wagon => place_wagon(sink, plan, x, ground, z, &palette),
        CellKind::Beacon => place_beacon(sink, plan, x, ground, z, &palette),
        CellKind::Ford => place_ford(sink, plan, x, ground, z, &palette),
        CellKind::Weir => place_weir(sink, plan, x, ground, z, &palette),
        CellKind::CutStone => place_cut_stone(sink, plan, x, ground, z, &palette),
        CellKind::HerbGarden => place_herb_garden(sink, x, ground, z, &palette),
        CellKind::Maypole => place_maypole(sink, plan, x, ground, z, &palette),
        CellKind::MarketCross => place_market_cross(sink, plan, x, ground, z, &palette),
        CellKind::Pillory => place_pillory(sink, plan, x, ground, z, &palette),
        CellKind::Ropewalk => place_ropewalk(sink, plan, x, ground, z, &palette),
        CellKind::Slipway => place_slipway(sink, plan, x, ground, z, &palette),
        CellKind::Sawpit => place_sawpit(sink, plan, x, ground, z, &palette),
    }
    apply_column_damage(sink, plan, x, z, kind, floor, ground, &palette);
    carve_fortress_mine(sink, plan, x, ground, z, &palette);
    // Harbour cranes used to punch mill walls. Restamp the mill envelope on
    // any lot cell that occupancy overwrote, except the wheel itself and
    // harbour hulls that later claimed the same water.
    if !matches!(
        kind,
        CellKind::Building
            | CellKind::WaterWheel
            | CellKind::Ship
            | CellKind::Boat
            | CellKind::Harbor
            | CellKind::Dock
            | CellKind::Quay
            | CellKind::Crane
            | CellKind::Breakwater
            | CellKind::Lighthouse
            | CellKind::MillRace
            | CellKind::Sluice
    ) && let Some(mill) = plan
        .lots
        .iter()
        .find(|lot| lot.kind == BuildingKind::Watermill && lot.rect.contains(x, z))
    {
        place_building(sink, plan, mill, x, ground, z, &palette);
    }
    for mill in plan
        .lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Windmill)
    {
        let (cx, cz) = mill.rect.center();
        let on_hub = x == cx && z == cz;
        let on_blade = on_mill_blade(x - cx, z - cz);
        if !on_hub && !on_blade {
            continue;
        }
        if mill.rect.contains(x, z)
            || (kind == CellKind::WindSail && mill_owns_sail(&plan.lots, mill, x, z))
        {
            place_mill_blades(sink, x, z, cx, cz, mill_floor(plan, mill));
        }
    }
}

fn column_kind(plan: &TownPlan, x: i32, z: i32) -> CellKind {
    if plan.occ.bounds.contains(x, z) {
        let kind = plan.occ.kind(x, z);
        if kind == CellKind::Empty {
            plan.border_roads
                .get(&(x, z))
                .copied()
                .unwrap_or(CellKind::Empty)
        } else {
            kind
        }
    } else {
        plan.border_roads
            .get(&(x, z))
            .copied()
            .unwrap_or(CellKind::Empty)
    }
}

fn occupy_raises(kind: CellKind) -> bool {
    !matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Pasture
            | CellKind::Harbor
            | CellKind::Dock
            | CellKind::CastleMoat
            | CellKind::Bridge
            | CellKind::Ship
            | CellKind::Boat
            | CellKind::Breakwater
            | CellKind::Lighthouse
            | CellKind::SiegeTrench
            | CellKind::CityDitch
            | CellKind::WaterWheel
            | CellKind::MillRace
            | CellKind::Sluice
            | CellKind::Ford
            | CellKind::Weir
            | CellKind::Slipway
            | CellKind::Boardwalk
    )
}

/// Stilt-town houses stand on posts in the water; do not dump cobble islands.
fn stilt_keeps_water(plan: &TownPlan, kind: CellKind) -> bool {
    plan.palette.is_stilt()
        && matches!(
            kind,
            CellKind::Building
                | CellKind::Eave
                | CellKind::Palisade
                | CellKind::PalisadeWalk
                | CellKind::PalisadeGate
                | CellKind::Boardwalk
        )
}

fn raise_out_of_water(
    sink: &mut impl BlockSink,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    for y in ground + 1..=sea {
        sink.put(x, y, z, palette.cobble);
    }
    sink.put(x, sea + 1, z, palette.grass);
}

fn column_is_wet(ground: i32, sea: i32) -> bool {
    ground < sea - 1
}

fn is_swamp_bed(id: pumpkin_data::BlockId) -> bool {
    id == Block::WATER.id
        || id == Block::BUBBLE_COLUMN.id
        || id == Block::MANGROVE_ROOTS.id
        || id == Block::MUDDY_MANGROVE_ROOTS.id
}

/// Highest dirt/stone/mud/water at or below `start`. Skips canopy, plants and
/// floating leftover masonry. Empty volume or a cave/ravine returns `fallback`
/// (planner dirt), never the leaf Y.
fn snap_through_canopy(sink: &impl BlockSink, x: i32, start: i32, z: i32, fallback: i32) -> i32 {
    let limit = (start - 192).max(sink.floor_min() + 3);
    let mut y = start;
    let mut air_run = 0i32;
    let mut saw_canopy = false;
    while y > limit {
        let Some(state) = sink.get(x, y, z) else {
            return fallback;
        };
        let id = Block::from_state_id(state.id).id;
        if is_swamp_bed(id) {
            return y;
        }
        if state.is_air() {
            air_run += 1;
            // Hanging fancy-oak / mangrove leaves sit ~8-24 above dirt.
            // Aborting at 16 left timber 174 at the planner Y (+23).
            let max_air = if saw_canopy { 28 } else { 16 };
            if air_run > max_air {
                return fallback;
            }
            y -= 1;
            continue;
        }
        air_run = 0;
        if is_vanilla_tree_part(id) || is_scatter_plant(id) || !state.is_full_cube() {
            saw_canopy |= is_vanilla_tree_part(id);
            y -= 1;
            continue;
        }
        // One-block leftover on the lawn (dirt, cobble, snow) is not the hill.
        if sink
            .get(x, y - 1, z)
            .is_some_and(|below| Block::from_state_id(below.id).id == Block::GRASS_BLOCK.id)
        {
            y -= 1;
            continue;
        }
        // Leftover eaves sit on air; real ground sits on more ground.
        if y > sink.floor_min() + 3 {
            let floating = sink.get(x, y - 1, z).is_none_or(|below| {
                if below.is_air() {
                    return true;
                }
                let bid = Block::from_state_id(below.id).id;
                is_vanilla_tree_part(bid) || is_scatter_plant(bid) || !below.is_full_cube()
            });
            if floating {
                y -= 1;
                continue;
            }
        }
        return y;
    }
    fallback
}

fn is_constructed_plinth(id: pumpkin_data::BlockId) -> bool {
    id == Block::COBBLESTONE.id
        || id == Block::MOSSY_COBBLESTONE.id
        || id == Block::STONE_BRICKS.id
        || id == Block::MOSSY_STONE_BRICKS.id
        || id == Block::CRACKED_STONE_BRICKS.id
        || id == Block::CHISELED_STONE_BRICKS.id
        || id == Block::MUD_BRICKS.id
        || id == Block::BRICKS.id
        || id == Block::CUT_SANDSTONE.id
        || id == Block::SMOOTH_SANDSTONE.id
        || id == Block::CUT_RED_SANDSTONE.id
        || id == Block::SMOOTH_RED_SANDSTONE.id
}

/// Walk leftover cobble / mud-brick stacks down to dirt. Wall columns
/// keep the first-solid snap so merlons are not caves.
fn snap_past_constructed_plinth(
    sink: &impl BlockSink,
    x: i32,
    start: i32,
    z: i32,
    fallback: i32,
) -> i32 {
    let limit = (start - 16).max(sink.floor_min() + 3);
    let mut y = start;
    while y > limit {
        let Some(state) = sink.get(x, y, z) else {
            return fallback;
        };
        let id = Block::from_state_id(state.id).id;
        if is_constructed_plinth(id) {
            y -= 1;
            continue;
        }
        if state.is_full_cube() && is_natural_ground(id) {
            return y;
        }
        return fallback;
    }
    fallback
}

fn is_deck_or_root(id: pumpkin_data::BlockId) -> bool {
    id == Block::OAK_PLANKS.id
        || id == Block::SPRUCE_PLANKS.id
        || id == Block::MANGROVE_PLANKS.id
        || id == Block::DARK_OAK_PLANKS.id
        || id == Block::OAK_SLAB.id
        || id == Block::SPRUCE_SLAB.id
        || id == Block::MANGROVE_SLAB.id
        || id == Block::DARK_OAK_SLAB.id
        || id == Block::OAK_FENCE.id
        || id == Block::SPRUCE_FENCE.id
        || id == Block::MANGROVE_FENCE.id
        || id == Block::MANGROVE_ROOTS.id
        || id == Block::MUDDY_MANGROVE_ROOTS.id
}

/// Neighbour grade for a house plinth: mud/dirt/water, not a boardwalk or root.
fn snap_outside_natural(sink: &impl BlockSink, x: i32, start: i32, z: i32, fallback: i32) -> i32 {
    let limit = (start - 48).max(sink.floor_min() + 3);
    let mut y = start;
    let mut air_run = 0i32;
    while y > limit {
        let Some(state) = sink.get(x, y, z) else {
            return fallback;
        };
        let id = Block::from_state_id(state.id).id;
        if id == Block::WATER.id || id == Block::BUBBLE_COLUMN.id {
            return y;
        }
        if state.is_air() {
            air_run += 1;
            if air_run > 40 {
                return fallback;
            }
            y -= 1;
            continue;
        }
        air_run = 0;
        if is_vanilla_tree_part(id)
            || is_scatter_plant(id)
            || is_constructed_plinth(id)
            || is_deck_or_root(id)
            || !state.is_full_cube()
        {
            y -= 1;
            continue;
        }
        if is_natural_ground(id) {
            return y;
        }
        y -= 1;
    }
    fallback
}

fn terrain_fill(palette: &Palette) -> &'static BlockState {
    if palette.kind.is_stilt() {
        Block::MUD.default_state
    } else {
        Block::DIRT.default_state
    }
}

fn strip_tree_column(sink: &mut impl BlockSink, x: i32, from: i32, to: i32, z: i32) {
    let air = Block::AIR.default_state;
    for y in from..=to {
        let Some(state) = sink.get(x, y, z) else {
            continue;
        };
        let id = Block::from_state_id(state.id).id;
        if is_vanilla_tree_part(id) || is_scatter_plant(id) {
            sink.put(x, y, z, air);
        }
    }
}

fn is_natural_ground(id: pumpkin_data::BlockId) -> bool {
    is_swamp_bed(id) || is_soft_ground(id) || is_stone_ground(id)
}

fn solid_terrain_above(sink: &impl BlockSink, x: i32, ground: i32, z: i32) -> bool {
    let top = ground + 16;
    for y in ground + 1..=top {
        let Some(state) = sink.get(x, y, z) else {
            continue;
        };
        if state.is_air() {
            continue;
        }
        let id = Block::from_state_id(state.id).id;
        if is_vanilla_tree_part(id) || is_scatter_plant(id) || !state.is_full_cube() {
            continue;
        }
        if is_natural_ground(id) {
            return true;
        }
    }
    false
}

/// Air Features plants, hanging canopy and leftover eaves. Leaves the hill.
/// Walks bottom-up so a dirt island on air collapses without cutting a hillside.
fn strip_open_ground_clutter(sink: &mut impl BlockSink, x: i32, from: i32, to: i32, z: i32) {
    let air = Block::AIR.default_state;
    if to < from {
        return;
    }
    for y in from..=to {
        let Some(state) = sink.get(x, y, z) else {
            continue;
        };
        let id = Block::from_state_id(state.id).id;
        if is_vanilla_tree_part(id) || is_scatter_plant(id) {
            sink.put(x, y, z, air);
            continue;
        }
        let floating = sink.get(x, y - 1, z).is_none_or(|below| {
            below.is_air() || {
                let bid = Block::from_state_id(below.id).id;
                is_vanilla_tree_part(bid) || is_scatter_plant(bid) || !below.is_full_cube()
            }
        });
        if floating {
            sink.put(x, y, z, air);
        }
    }
}

fn is_soft_ground(id: pumpkin_data::BlockId) -> bool {
    id == Block::DIRT.id
        || id == Block::GRASS_BLOCK.id
        || id == Block::COARSE_DIRT.id
        || id == Block::PODZOL.id
        || id == Block::ROOTED_DIRT.id
        || id == Block::MUD.id
        || id == Block::PACKED_MUD.id
        || id == Block::SAND.id
        || id == Block::RED_SAND.id
        || id == Block::GRAVEL.id
        || id == Block::CLAY.id
        || id == Block::MOSS_BLOCK.id
        || id == Block::SNOW_BLOCK.id
}

fn is_stone_ground(id: pumpkin_data::BlockId) -> bool {
    id == Block::STONE.id
        || id == Block::GRANITE.id
        || id == Block::DIORITE.id
        || id == Block::ANDESITE.id
        || id == Block::DEEPSLATE.id
        || id == Block::TUFF.id
        || id == Block::SANDSTONE.id
        || id == Block::RED_SANDSTONE.id
        || id == Block::TERRACOTTA.id
}

/// 1–2 block contour bands so a lot or wall steps with the hill.
const CONTOUR_TERRACE: i32 = 2;

fn contour_terrace(y: i32) -> i32 {
    y - y.rem_euclid(CONTOUR_TERRACE)
}

fn follow_floor(plan: &TownPlan, x: i32, z: i32) -> i32 {
    contour_terrace(plan.heights.height(x, z).max(plan.heights.sea_level + 2))
}

/// Wall and city-surface Y on the real column, not the step-8 planner grid.
fn grade_follow(ground: i32, sea: i32) -> i32 {
    let want = contour_terrace(ground.max(sea));
    if column_is_wet(ground, sea) {
        want
    } else {
        want.clamp(ground - MAX_CUT, ground + MAX_CUT_FILL)
    }
}

fn wall_torch_state(dir: Dir) -> &'static BlockState {
    let facing = match dir {
        Dir::North => HorizontalFacing::North,
        Dir::South => HorizontalFacing::South,
        Dir::East => HorizontalFacing::East,
        Dir::West => HorizontalFacing::West,
    };
    let props = WallTorchLikeProperties { facing };
    BlockState::from_id(props.to_state_id(&Block::WALL_TORCH))
}

fn hanging_lantern_state() -> &'static BlockState {
    let mut props = LanternLikeProperties::default(&Block::LANTERN);
    props.hanging = true;
    props.waterlogged = false;
    BlockState::from_id(props.to_state_id(&Block::LANTERN))
}

fn is_light_source(state: &BlockState) -> bool {
    let id = Block::from_state_id(state.id).id;
    id == Block::TORCH.id
        || id == Block::WALL_TORCH.id
        || id == Block::LANTERN.id
        || id == Block::SOUL_LANTERN.id
}

fn mine_passable(state: Option<&BlockState>) -> bool {
    match state {
        None => false,
        Some(state) if state.is_air() => true,
        Some(state) => !state.is_full_cube(),
    }
}

fn city_surface_y(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) -> i32 {
    if !in_cathedral_city(plan, x, z) {
        return ground;
    }
    let y = grade_follow(ground, plan.heights.sea_level);
    if y > ground + MAX_CUT_FILL {
        return ground;
    }
    if y > ground {
        for yy in ground..y {
            sink.put(x, yy, z, palette.cobble);
        }
    } else if y < ground {
        clear_above(sink, x, y + 1, ground, z);
    }
    y
}

fn lot_height_range(plan: &TownPlan, lot: &Lot) -> (i32, i32) {
    if lot.rect.width().saturating_mul(lot.rect.depth()) <= 400 {
        plan.heights.rect_range(lot.rect)
    } else {
        plan.heights.range(
            lot.rect.min_x,
            lot.rect.min_z,
            lot.rect.max_x,
            lot.rect.max_z,
        )
    }
}

/// Bay width for split-level house floors (1–2 block terraces).
const HOUSE_BAY: i32 = 4;

fn bay_terrace_floor(plan: &TownPlan, lot: &Lot, x: i32, z: i32) -> i32 {
    let g = plan.heights.height(x, z) - 1;
    let r = lot.rect;
    let x0 = r.min_x + (x - r.min_x).div_euclid(HOUSE_BAY) * HOUSE_BAY;
    let z0 = r.min_z + (z - r.min_z).div_euclid(HOUSE_BAY) * HOUSE_BAY;
    let x1 = (x0 + HOUSE_BAY - 1).min(r.max_x);
    let z1 = (z0 + HOUSE_BAY - 1).min(r.max_z);
    let want = contour_terrace(plan.heights.mean(x0, z0, x1, z1));
    let (lo, hi) = plan.heights.range(x0, z0, x1, z1);
    let plate_lo = hi - 1 - MAX_CUT;
    let plate_hi = lo - 1 + MAX_CUT_FILL;
    if plate_lo <= plate_hi {
        want.clamp(plate_lo, plate_hi)
            .clamp(g - MAX_CUT, g + MAX_CUT_FILL)
    } else {
        want.clamp(g - MAX_CUT, g + MAX_CUT_FILL)
    }
}

/// 1–2 block terrace on the real column, so every sloped lot steps.
fn live_terrace_floor(ground: i32) -> i32 {
    contour_terrace(ground + 1).clamp(ground - MAX_CUT, ground + MAX_CUT_FILL)
}

/// One plate for the whole tower so walls, cap and sail hub share a Y.
fn mill_tower_floor(plan: &TownPlan, lot: &Lot) -> i32 {
    let sea = plan.heights.sea_level + 2;
    let (cx, cz) = lot.rect.center();
    let (lo, hi) = lot_height_range(plan, lot);
    let plate_lo = hi - 1 - MAX_CUT;
    let plate_hi = lo - 1 + MAX_CUT_FILL;
    let want = if plan.palette.is_stilt() {
        let h = plan.heights.height(cx, cz);
        if h < plan.heights.sea_level {
            // Keep fill at 3 over water; the living deck is the mill floor.
            sea
        } else {
            contour_terrace(h)
        }
    } else {
        contour_terrace(plan.heights.height(cx, cz))
    };
    if plate_lo <= plate_hi {
        want.clamp(plate_lo, plate_hi)
    } else {
        want
    }
}

fn mill_column_floor(plan: &TownPlan, lot: &Lot, x: i32, z: i32) -> i32 {
    let g = plan.heights.height(x, z) - 1;
    mill_tower_floor(plan, lot).clamp(g - MAX_CUT, g + MAX_CUT_FILL)
}

/// Floor Y for one column of `lot`: a 1–2 block terrace per bay, not a mean plate.
pub(crate) fn lot_stamp_floor(plan: &TownPlan, lot: &Lot, x: i32, z: i32) -> i32 {
    if lot.kind == BuildingKind::Windmill || lot.kind == BuildingKind::Barn {
        return mill_column_floor(plan, lot, x, z);
    }
    if plan.palette.is_stilt() {
        let h = plan.heights.height(x, z);
        if h < plan.heights.sea_level {
            return plan.heights.sea_level + STILT_FLOOR_ABOVE_SEA;
        }
        return live_terrace_floor(h - 1);
    }
    bay_terrace_floor(plan, lot, x, z)
}

/// Living floor: 1-2 terrace per 4-block bay, clamped to snapped dirt.
/// Per-column `live_terrace_floor` steps more, but adjacent floors then
/// differ by more than 2 and the watertight flood leaks cottages.
fn living_floor(plan: &TownPlan, lot: &Lot, x: i32, z: i32, ground: i32) -> i32 {
    let sea = plan.heights.sea_level;
    if plan.palette.is_stilt() && column_is_wet(ground, sea) {
        return sea + STILT_FLOOR_ABOVE_SEA;
    }
    if lot.kind == BuildingKind::Windmill || lot.kind == BuildingKind::Barn {
        return mill_tower_floor(plan, lot).clamp(ground - MAX_CUT, ground + MAX_CUT_FILL);
    }
    bay_terrace_floor(plan, lot, x, z).clamp(ground - MAX_CUT, ground + MAX_CUT_FILL)
}

fn church_mass_floor(plan: &TownPlan, x: i32, z: i32, rect: Rect) -> i32 {
    if in_cathedral_city(plan, x, z) {
        follow_floor(plan, x, z)
    } else {
        ridge_floor(plan, rect)
    }
}

/// One floor Y for a castle building so walls and roofs do not smear down a slope.
pub(crate) fn ridge_floor(plan: &TownPlan, rect: crate::geom::Rect) -> i32 {
    let mean = plan
        .heights
        .mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
    let (_, _, peak) = plan
        .heights
        .peak(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
    ((mean + peak) / 2 - 1).max(plan.heights.sea_level + 2)
}

fn clamped_ridge(plan: &TownPlan, rect: crate::geom::Rect, ground: i32) -> i32 {
    ridge_floor(plan, rect).clamp(ground - MAX_CUT, ground + MAX_CUT_FILL)
}

fn place_stilt_post(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let r = lot.rect;
    let along = match lot.facing {
        Dir::North | Dir::South => x - r.min_x,
        Dir::East | Dir::West => z - r.min_z,
    };
    let ix = x - r.min_x;
    let iz = z - r.min_z;
    let post = r.is_corner(x, z)
        || (r.on_edge(x, z) && along % 3 == 0)
        || (!r.on_edge(x, z) && ix % 3 == 0 && iz % 3 == 0);
    let bed = ground.max(floor - 12).min(floor) - 2;
    let start = bed.max(sink.floor_min() + 2);
    let deck = floor - 1;
    if post {
        for y in start..deck {
            sink.put(x, y, z, palette.log);
        }
    }
    sink.put(x, deck, z, palette.planks);
}

fn lowest_adjacent_outside(
    sink: &impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    z: i32,
    ground: i32,
    floor: i32,
) -> i32 {
    let sea = plan.heights.sea_level;
    let mut lo = ground;
    for dir in Dir::ALL {
        for step in 1..=2 {
            let nx = x + dir.dx() * step;
            let nz = z + dir.dz() * step;
            if lot.rect.contains(nx, nz) {
                continue;
            }
            let planned = plan.heights.height(nx, nz).saturating_sub(1);
            lo = lo.min(planned);
            let start = floor.max(ground).max(planned).max(sea) + 4;
            let real = snap_outside_natural(sink, nx, start, nz, planned);
            lo = lo.min(real);
        }
    }
    lo
}

/// Replace masonry under a wall line above the third course, so a downhill
/// face is mud or dirt rather than a 6-16 brick plinth.
fn shave_wall_foundation(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if !lot.rect.on_edge(x, z) {
        return;
    }
    let outside = lowest_adjacent_outside(sink, plan, lot, x, z, ground, floor);
    let cap = outside + MAX_FOUNDATION;
    if cap + 1 >= floor {
        return;
    }
    for y in (cap + 1)..floor {
        let Some(state) = sink.get(x, y, z) else {
            sink.put(x, y, z, terrain_fill(palette));
            continue;
        };
        let id = Block::from_state_id(state.id).id;
        if is_constructed_plinth(id) {
            sink.put(x, y, z, terrain_fill(palette));
        }
    }
}

fn foundation(
    sink: &mut impl BlockSink,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation_capped(sink, x, floor, ground, z, palette, ground, true);
}

fn foundation_capped(
    sink: &mut impl BlockSink,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    exterior: i32,
    seal_to_floor: bool,
) {
    let ymin = sink.floor_min() + 2;
    let start = (ground.min(floor) - 2).max(ymin);
    let visible_cap = exterior + MAX_FOUNDATION;
    let plinth = floor.min(ground + MAX_FOUNDATION).min(visible_cap);
    // Buried fill below exterior grade so shore pilings are continuous, even
    // when this column's ground is the beach above the neighbour water.
    let buried_lo = (exterior.min(ground).min(floor) - 2).max(ymin);
    if buried_lo <= exterior.min(floor - 1) {
        for y in buried_lo..=exterior.min(floor - 1) {
            let mossy = (x + z + y) % 8 == 0;
            sink.put(x, y, z, palette.foundation(mossy));
        }
    }
    let end = (plinth - 1).max(start).min(visible_cap);
    if start <= end {
        for y in start..=end {
            let mossy = (x + z + y) % 8 == 0;
            sink.put(x, y, z, palette.foundation(mossy));
        }
    }
    if floor > plinth {
        // Never fill from a downhill neighbour up to a canopy-high floor.
        let fill_from = plinth.max(start);
        let fill_to = if seal_to_floor {
            floor
        } else {
            floor.min(ground + MAX_CUT_FILL)
        };
        if fill_from < fill_to {
            for y in fill_from..fill_to {
                // Visible plinth is 3 against the lowest outside ground.
                // Above that, mud or dirt so a downhill face is not masonry.
                if y <= visible_cap {
                    sink.put(x, y, z, palette.foundation((x + z + y) % 8 == 0));
                } else {
                    sink.put(x, y, z, terrain_fill(palette));
                }
            }
        }
    }
    if ground > floor + MAX_CUT {
        sink.put(x, ground, z, palette.cobble);
    }
}

/// Wider stone footing when a shoreline column would otherwise be a 1-wide pillar.
fn widen_piling(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.heights.sea_level;
    let lot_mean = plan
        .lots
        .iter()
        .find(|lot| lot.id == plan.occ.lot(x, z))
        .map_or(ground + 1, |lot| {
            plan.heights.mean(
                lot.rect.min_x,
                lot.rect.min_z,
                lot.rect.max_x,
                lot.rect.max_z,
            )
        });
    // Dry hill houses must not drop a cobble pillar to sea. Shore lots
    // (mean within 16 of the waterline) still get a footing.
    if lot_mean > sea + 16 && ground > sea + 12 {
        return;
    }
    let bed = ground.min(plan.heights.height(x, z) - 1).min(sea);
    if floor - bed <= MAX_FOUNDATION {
        return;
    }
    let lot = plan.lots.iter().find(|lot| lot.id == plan.occ.lot(x, z));
    let exterior = lot.map_or(ground, |lot| {
        lowest_adjacent_outside(sink, plan, lot, x, z, ground, floor)
    });
    let foot = bed.max(sink.floor_min() + 2);
    let visible_cap = exterior + MAX_FOUNDATION;
    let house = lot.is_some_and(|lot| {
        matches!(
            lot.kind,
            BuildingKind::Cottage
                | BuildingKind::Timber
                | BuildingKind::Townhouse
                | BuildingKind::Longhouse
                | BuildingKind::Blacksmith
                | BuildingKind::Tavern
        )
    });
    // Shore houses must be solid from bed to the lot floor. Towers and keeps
    // keep a 3-block plinth so dirt fill does not open a leak. Stilt towns
    // stay on posts; this pad was raising mangrove dry lots.
    let top = if house && !plan.palette.is_stilt() && ground <= sea + 16 {
        floor.max(lot_mean.max(sea + 2))
    } else {
        floor.min(visible_cap + 1)
    };
    for y in foot..top {
        if y <= visible_cap {
            sink.put(x, y, z, palette.foundation(y <= sea));
        } else {
            sink.put(x, y, z, terrain_fill(palette));
        }
    }
    // Do not stamp masonry onto neighbouring open ground. WFC houses also
    // keep every solid inside the lot, including stilts.
    if plan.palette.is_stilt()
        || plan
            .lots
            .iter()
            .find(|lot| lot.id == plan.occ.lot(x, z))
            .is_some_and(|lot| lot.wfc.is_some())
    {
        return;
    }
    for dz in -1..=1 {
        for dx in -1..=1 {
            if dx == 0 && dz == 0 {
                continue;
            }
            let nx = x + dx;
            let nz = z + dz;
            if !plan.bounds.contains(nx, nz) {
                continue;
            }
            let ng = plan.heights.height(nx, nz) - 1;
            if ng >= floor - 2 {
                continue;
            }
            let nkind = plan.occ.kind(nx, nz);
            if occupy_raises(nkind)
                && nkind == CellKind::Building
                && plan.occ.lot(nx, nz) != plan.occ.lot(x, z)
            {
                continue;
            }
            if nkind.is_castle()
                || matches!(
                    nkind,
                    CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Ship
                        | CellKind::Boat
                )
            {
                continue;
            }
            let nbed = ng.min(sea).max(sink.floor_min() + 2);
            for y in nbed..=(sea + 1).min(floor - 1) {
                sink.put(nx, y, nz, palette.cobble);
            }
        }
    }
}

fn terrace_edge(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    z: i32,
    palette: &Palette,
) {
    let lower = Dir::ALL
        .iter()
        .any(|dir| plan.heights.height(x + dir.dx(), z + dir.dz()) < floor - 1);
    if lower {
        sink.put(x, floor, z, palette.cobble);
        sink.put(x, floor + 1, z, palette.cobble_wall);
    }
}

fn clear_above(sink: &mut impl BlockSink, x: i32, from: i32, to: i32, z: i32) {
    let air = Block::AIR.default_state;
    for y in from..=to {
        sink.put(x, y, z, air);
    }
}

fn place_road(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    stair: Option<Dir>,
) {
    let mix = (x * 3 + z * 7).unsigned_abs();
    let country = !plan.town.inflate(6).contains(x, z);
    let city = in_cathedral_city(plan, x, z);
    let y = ground;
    let block = if country && !city {
        match mix % 5 {
            0 | 1 => palette.path,
            2 => Block::COARSE_DIRT.default_state,
            _ => palette.gravel,
        }
    } else {
        match mix % 5 {
            0 | 1 => palette.path,
            2 => palette.gravel,
            _ => palette.cobble,
        }
    };
    sink.put(x, y, z, block);
    clear_above(sink, x, y + 1, y + 3, z);
    if let Some(dir) = stair {
        sink.put(x, y + 1, z, stair_state(palette.cobble_stairs, dir));
    }
}

fn place_market(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground, z, palette.gravel);
    clear_above(sink, x, ground + 1, ground + 3, z);
    if palette.kind.is_desert() {
        if (x + z) % 4 == 0 {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(
                x,
                ground + 2,
                z,
                if (x + z) % 8 == 0 {
                    Block::ORANGE_TERRACOTTA.default_state
                } else {
                    Block::RED_TERRACOTTA.default_state
                },
            );
            if (x + z) % 12 == 0 {
                sink.put(x, ground + 3, z, Block::LANTERN.default_state);
            }
        }
        if (x % 9 == 0) && (z % 9 == 0) {
            sink.put(x, ground, z, palette.bricks);
            sink.put(x, ground + 1, z, Block::WATER.default_state);
            sink.put(x, ground + 2, z, palette.brick_wall);
        }
        return;
    }
    if (x + z) % 7 == 0 {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, Block::WHITE_WOOL.default_state);
        sink.put(x, ground + 3, z, Block::LANTERN.default_state);
    }
    if (x % 8 == 0) && (z % 8 == 0) {
        sink.put(x, ground + 1, z, palette.bricks);
        sink.put(x, ground + 2, z, palette.brick_wall);
        sink.put(x, ground + 3, z, Block::LANTERN.default_state);
    }
}

fn place_plaza(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::RoadsideInn)
    {
        place_inn_yard(sink, plan, x, ground, z, palette);
        return;
    }
    let y = city_surface_y(sink, plan, x, ground, z, palette);
    let mix = (x.wrapping_mul(3) + z).unsigned_abs() % 5;
    sink.put(
        x,
        y,
        z,
        if mix == 0 {
            palette.cobble
        } else {
            palette.gravel
        },
    );
    terrace_edge(sink, plan, x, y, z, palette);
    clear_above(sink, x, y + 1, y + 3, z);
    if (x + z) % 6 == 0 {
        sink.put(x, y + 1, z, palette.cobble);
        sink.put(x, y + 2, z, palette.fence);
        sink.put(x, y + 3, z, Block::LANTERN.default_state);
    } else if (x.wrapping_mul(5) + z) % 15 == 0 {
        sink.put(x, y + 1, z, Block::HAY_BLOCK.default_state);
    }
}

fn place_fountain(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let (wx, wz) = plan.well;
    let dx = x - wx;
    let dz = z - wz;
    sink.put(x, ground, z, palette.bricks);
    let town_ring = dx.abs() <= 5 && dz.abs() <= 5;
    let cluster_edge = Dir::ALL.iter().any(|dir| {
        !matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::Fountain | CellKind::Well | CellKind::Market
        )
    });
    if (town_ring && dx.abs() <= 1 && dz.abs() <= 1) || (!town_ring && !cluster_edge) {
        sink.put(x, ground + 1, z, Block::WATER.default_state);
        return;
    }
    let face = if dx.abs() >= dz.abs() {
        if dx < 0 { Dir::East } else { Dir::West }
    } else if dz < 0 {
        Dir::South
    } else {
        Dir::North
    };
    sink.put(x, ground + 1, z, stair_state(palette.brick_stairs, face));
    if town_ring && dx == 0 && dz.abs() == 3 {
        sink.put(x, ground + 2, z, palette.bricks);
        sink.put(x, ground + 3, z, palette.brick_wall);
        sink.put(x, ground + 4, z, Block::LANTERN.default_state);
    }
}

fn place_orchard(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.grass);
    clear_above(sink, x, ground + 1, ground + 6, z);
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::HermitTower)
    {
        let edge = Dir::ALL
            .iter()
            .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::Orchard);
        if edge {
            sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
        } else {
            match (x + z * 3).unsigned_abs() % 5 {
                0 => sink.put(x, ground + 1, z, Block::POPPY.default_state),
                1 => sink.put(x, ground + 1, z, Block::DANDELION.default_state),
                2 => sink.put(x, ground + 1, z, Block::HAY_BLOCK.default_state),
                3 => {
                    sink.put(x, ground + 1, z, palette.log);
                    sink.put(x, ground + 2, z, Block::LANTERN.default_state);
                }
                _ => sink.put(x, ground + 1, z, Block::FERN.default_state),
            }
        }
        return;
    }
    if plan.has_scene(x, z, crate::scenes::SceneKind::HuntingLodge) {
        place_deer_park_column(sink, x, ground, z, palette);
        return;
    }
    let grid = (x.div_euclid(4) + z.div_euclid(4) + plan.seed as i32).unsigned_abs();
    if x % 4 == 0 && z % 4 == 0 {
        sink.put(x, ground + 1, z, palette.log);
        sink.put(x, ground + 2, z, palette.log);
        sink.put(x, ground + 3, z, palette.leaves);
        sink.put(x, ground + 4, z, palette.leaves);
    } else if grid % 7 == 0 {
        sink.put(x, ground + 1, z, Block::POPPY.default_state);
    }
}

fn park_oak_at(x: i32, z: i32) -> bool {
    x.rem_euclid(8) == 1 && z.rem_euclid(8) == 1
}

fn place_deer_park_column(
    sink: &mut impl BlockSink,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if park_oak_at(x, z) {
        sink.put(x, ground + 1, z, palette.log);
        sink.put(x, ground + 2, z, palette.log);
        sink.put(x, ground + 3, z, palette.leaves);
        sink.put(x, ground + 4, z, palette.leaves);
        sink.put(x, ground + 5, z, palette.leaves);
    }
}

fn place_pasture(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    strip_open_ground_clutter(sink, x, ground + 1, ground + 8, z);
    if !solid_terrain_above(sink, x, ground, z) {
        sink.put(x, ground, z, palette.grass);
    }
    let edge = Dir::ALL.iter().any(|dir| {
        !matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::Pasture | CellKind::FarmEdge
        )
    });
    if plan.has_scene(x, z, crate::scenes::SceneKind::HuntingLodge) {
        let near_kennel = (0..=4).any(|step| {
            Dir::ALL.iter().any(|dir| {
                plan.occ.kind(x + dir.dx() * step, z + dir.dz() * step) == CellKind::Cage
            })
        });
        if near_kennel {
            sink.put(x, ground, z, palette.path);
            let run_edge = Dir::ALL.iter().any(|dir| {
                !matches!(
                    plan.occ.kind(x + dir.dx(), z + dir.dz()),
                    CellKind::Pasture
                        | CellKind::FarmEdge
                        | CellKind::FieldWall
                        | CellKind::Cage
                        | CellKind::Orchard
                )
            });
            if run_edge {
                sink.put(x, ground + 1, z, palette.fence);
                sink.put(x, ground + 2, z, palette.fence);
            }
            return;
        }
        let edge = Dir::ALL.iter().any(|dir| {
            !matches!(
                plan.occ.kind(x + dir.dx(), z + dir.dz()),
                CellKind::Pasture
                    | CellKind::FarmEdge
                    | CellKind::FieldWall
                    | CellKind::Orchard
                    | CellKind::Cage
            )
        });
        if edge {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(x, ground + 2, z, palette.fence);
            return;
        }
        let rect = blob_of(plan, x, z, CellKind::Pasture);
        let (cx, cz) = rect.center();
        if z == cz && (x - cx).abs() <= 1 {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(x, ground + 2, z, Block::HAY_BLOCK.default_state);
            sink.put(x, ground + 3, z, palette.fence);
            return;
        }
        if x == cx && z == cz + 2 {
            sink.put(x, ground + 1, z, Block::CAULDRON.default_state);
        }
        return;
    }
    if edge {
        sink.put(x, ground + 1, z, palette.fence);
        if (x + z) % 4 == 0 {
            sink.put(x, ground + 2, z, palette.fence);
        }
    } else if (x + z) % 13 == 0 {
        sink.put(x, ground + 1, z, Block::HAY_BLOCK.default_state);
    } else if (x.wrapping_mul(3) + z).rem_euclid(17) == 0 {
        sink.put(x, ground + 1, z, Block::WHITE_WOOL.default_state);
    }
}

fn place_grave(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(
        x,
        ground,
        z,
        if (x + z) % 2 == 0 {
            palette.path
        } else {
            palette.grass
        },
    );
    clear_above(sink, x, ground + 1, ground + 5, z);
    let mix = (x.wrapping_mul(19) + z.wrapping_mul(11)).unsigned_abs();
    if mix % 9 == 0 {
        sink.put(x, ground + 1, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, ground + 2, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, ground + 3, z, Block::DARK_OAK_LEAVES.default_state);
        sink.put(x, ground + 4, z, Block::DARK_OAK_LEAVES.default_state);
    } else if x % 2 == 0 && z % 2 == 0 {
        sink.put(x, ground + 1, z, palette.cobble);
        sink.put(x, ground + 2, z, palette.brick_wall);
        if mix % 5 == 0 {
            sink.put(x, ground + 3, z, palette.slab);
        }
    } else if mix % 7 == 0 {
        sink.put(x, ground + 1, z, Block::POPPY.default_state);
    }
}

fn place_palisade(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::TollBridge) {
        let y = ground.max(plan.heights.sea_level) + 3;
        for yy in ground.min(plan.heights.sea_level).max(sink.floor_min() + 2)..=y {
            sink.put(x, yy, z, palette.bricks);
        }
        sink.put(x, y + 1, z, palette.brick_wall);
        return;
    }
    if plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold) {
        place_stronghold_palisade(sink, x, ground, z);
        return;
    }
    let bandit = plan.scene_at(x, z).is_some_and(|scene| {
        matches!(
            scene.kind,
            crate::scenes::SceneKind::BanditHideout | crate::scenes::SceneKind::BanditWarCamp
        )
    });
    let war_camp = plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp);
    let jitter = (x.wrapping_mul(5) + z.wrapping_mul(3)).unsigned_abs() % 3;
    let top = if war_camp {
        3 + jitter as i32
    } else if bandit {
        3
    } else {
        5
    };
    let (post, rail) = if palette.kind.is_nordic() || palette.kind.is_stilt() {
        (palette.log, palette.fence)
    } else {
        (
            Block::DARK_OAK_LOG.default_state,
            Block::DARK_OAK_FENCE.default_state,
        )
    };
    if palette.kind.is_stilt() {
        let sea = plan.heights.sea_level;
        let bed = ground
            .clamp(sea - MAX_CUT_FILL, sea)
            .max(sink.floor_min() + 2);
        let post_top = sea + 4;
        // Every third column is a post from the bed; the two between stay
        // open so water shows through. Rails sit on the posts only.
        if (x + z) % 3 == 0 {
            for y in bed..=post_top {
                sink.put(x, y, z, post);
            }
            sink.put(x, post_top + 1, z, rail);
            if (x + z) % 9 == 0 {
                sink.put(x, post_top + 2, z, Block::BLACK_BANNER.default_state);
            }
        }
        let _ = top;
        return;
    }
    sink.put(x, ground, z, palette.cobble);
    for y in ground + 1..=ground + top {
        sink.put(x, y, z, post);
    }
    sink.put(x, ground + top + 1, z, rail);
    if war_camp && jitter == 0 {
        sink.put(x, ground + top + 2, z, rail);
    }
    if bandit {
        if (x + z) % 6 == 0 {
            sink.put(x, ground + top + 2, z, Block::BLACK_BANNER.default_state);
        }
        return;
    }
    sink.put(x, ground + 7, z, rail);
    if (x + z) % 8 == 0 {
        sink.put(x, ground + 8, z, Block::BLACK_BANNER.default_state);
    }
}

fn place_palisade_walk(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 5, z);
    if plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp) {
        sink.put(x, ground + 1, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, ground + 2, z, Block::DARK_OAK_SLAB.default_state);
        sink.put(x, ground + 3, z, Block::DARK_OAK_FENCE.default_state);
        if (x + z) % 2 == 0 {
            sink.put(x, ground + 4, z, Block::DARK_OAK_FENCE.default_state);
        }
        return;
    }
    sink.put(x, ground + 3, z, Block::DARK_OAK_FENCE.default_state);
    sink.put(x, ground + 4, z, Block::DARK_OAK_SLAB.default_state);
    if (x + z) % 3 == 0 {
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::DARK_OAK_FENCE.default_state);
    }
}

fn place_tent(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.scene_at(x, z).is_some_and(|scene| {
        matches!(
            scene.kind,
            crate::scenes::SceneKind::Tourney | crate::scenes::SceneKind::SiegeCamp
        )
    }) {
        place_tourney_pavilion(sink, plan, x, ground, z, palette);
        return;
    }
    place_ridge_tent(sink, plan, x, ground, z, palette, false);
}

fn place_camp_court(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let over_ravine = Dir::ALL.iter().any(|dir| {
        matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::SiegeTrench
        )
    });
    if over_ravine {
        sink.put(x, ground, z, Block::SPRUCE_LOG.default_state);
        sink.put(x, ground + 1, z, Block::SPRUCE_FENCE.default_state);
        clear_above(sink, x, ground + 2, ground + 6, z);
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::Quarry)
    {
        place_quarry_pit(sink, plan, x, ground, z, palette);
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::SiegeCamp)
    {
        place_siege_cook(sink, plan, x, ground, z, palette);
        return;
    }
    sink.put(x, ground, z, palette.path);
    clear_above(sink, x, ground + 1, ground + 6, z);
    if plan.scene_at(x, z).is_some_and(|scene| {
        matches!(
            scene.kind,
            crate::scenes::SceneKind::BanditHideout | crate::scenes::SceneKind::BanditWarCamp
        )
    }) {
        let blob = blob_of(plan, x, z, CellKind::CampCourt);
        let (cx, cz) = blob.center();
        let cheb = (x - cx).abs().max((z - cz).abs());
        if cheb == 0 {
            sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
            sink.put(x, ground + 2, z, Block::IRON_BARS.default_state);
            sink.put(x, ground + 3, z, Block::CAULDRON.default_state);
            return;
        }
        if cheb == 1 {
            sink.put(x, ground + 1, z, Block::OAK_LOG.default_state);
            sink.put(x, ground + 2, z, Block::SPRUCE_SLAB.default_state);
            return;
        }
        if cheb == 2 && (x == cx || z == cz) {
            sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, ground + 2, z, Block::IRON_BARS.default_state);
            return;
        }
        if cheb == 2 && plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp) {
            sink.put(x, ground + 1, z, Block::OAK_LOG.default_state);
            return;
        }
    }
    let mix = (x.wrapping_mul(13) + z.wrapping_mul(7)).unsigned_abs();
    if mix % 28 == 0 {
        sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
    } else if mix % 22 == 0 {
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 3, z, Block::BLACK_BANNER.default_state);
    }
}

const QUARRY_STEP: i32 = 3;

fn quarry_scene_downhill(plan: &TownPlan, x: i32, z: i32, pit: Rect) -> Dir {
    plan.scenes
        .iter()
        .find(|scene| scene.kind == crate::scenes::SceneKind::Quarry && scene.rect.contains(x, z))
        .map_or_else(
            || crate::scenes::quarry_downhill(&plan.heights, pit),
            |scene| crate::scenes::quarry_downhill(&plan.heights, scene.rect),
        )
}

fn quarry_bench_stone(t: i32, x: i32, z: i32, y: i32, palette: &Palette) -> &'static BlockState {
    let mix = (x.wrapping_mul(7) + z.wrapping_mul(11) + y).unsigned_abs();
    match t {
        0 => {
            if mix % 3 == 0 {
                Block::TUFF.default_state
            } else {
                palette.cobble
            }
        }
        1 => palette.andesite,
        2 => {
            if mix % 3 == 0 {
                Block::GRANITE.default_state
            } else {
                Block::STONE.default_state
            }
        }
        3 => palette.bricks,
        4 => palette.mossy_bricks,
        5 => Block::COBBLED_DEEPSLATE.default_state,
        _ => palette.cracked_bricks,
    }
}

fn place_quarry_pit(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let pit = blob_of(plan, x, z, CellKind::CampCourt);
    let downhill = quarry_scene_downhill(plan, x, z, pit);
    write_quarry_bench(sink, plan, pit, downhill, x, ground, z, palette, true);
}

fn write_quarry_bench(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    pit: Rect,
    downhill: Dir,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    decorate: bool,
) {
    let (cx, cz) = pit.center();
    let (lo, hi) = plan
        .heights
        .range(pit.min_x, pit.min_z, pit.max_x, pit.max_z);
    let n_steps = ((hi - lo) / QUARRY_STEP + 2).clamp(4, 7);
    let span = match downhill {
        Dir::South | Dir::North => pit.depth(),
        Dir::East | Dir::West => pit.width(),
    }
    .max(1);
    let from_uphill = match downhill {
        Dir::South => z - pit.min_z,
        Dir::North => pit.max_z - z,
        Dir::East => x - pit.min_x,
        Dir::West => pit.max_x - x,
    };
    let t = (from_uphill * n_steps / span).clamp(0, n_steps);
    let pit_floor = (hi - n_steps * QUARRY_STEP).min(lo - 4);
    let floor = pit_floor + t * QUARRY_STEP;
    let on_ramp = match downhill {
        Dir::South | Dir::North => (x - cx).abs() <= 1,
        Dir::East | Dir::West => (z - cz).abs() <= 1,
    };
    let face_lo = (floor - QUARRY_STEP + 1).max(sink.floor_min());
    for y in face_lo..=floor {
        sink.put(x, y, z, quarry_bench_stone(t, x, z, y, palette));
    }
    let next_t = ((from_uphill + 1) * n_steps / span).clamp(0, n_steps);
    let lip = next_t > t;
    if on_ramp {
        let cut = (from_uphill * (hi - pit_floor).max(1) / span).clamp(0, hi - pit_floor);
        let ramp = (hi - cut).max(pit_floor);
        sink.put(x, ramp, z, palette.andesite);
        if ramp < ground && (x + z) & 1 == 0 {
            sink.put(x, ramp + 1, z, stair_state(palette.cobble_stairs, downhill));
            sink.put(x, ramp + 2, z, Block::RAIL.default_state);
        } else {
            sink.put(x, ramp + 1, z, Block::RAIL.default_state);
            if decorate && (x + z).rem_euclid(6) == 0 {
                sink.put(x, ramp + 2, z, Block::CHEST.default_state);
            }
        }
        clear_above(sink, x, ramp + 3, ground.max(hi) + 10, z);
        return;
    }
    clear_above(sink, x, floor + 1, ground.max(hi) + 10, z);
    if !decorate {
        return;
    }
    if lip {
        sink.put(x, floor + 1, z, stair_state(palette.brick_stairs, downhill));
    } else if (x + z).rem_euclid(3) == 0 {
        sink.put(
            x,
            floor + 1,
            z,
            match (x + z).rem_euclid(9) {
                0 => palette.bricks,
                3 => Block::STONE.default_state,
                _ => palette.slab,
            },
        );
    }
}

fn place_siege_cook(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let blob = blob_of(plan, x, z, CellKind::CampCourt);
    let (cx, cz) = blob.center();
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 6, z);
    if x == cx && z == cz {
        sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
        return;
    }
    if (x - cx).abs() + (z - cz).abs() == 1 && x == cx {
        sink.put(x, ground + 1, z, Block::CAULDRON.default_state);
        return;
    }
    if blob.is_corner(x, z) {
        sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::OAK_TRAPDOOR.default_state);
        return;
    }
    if (x + z) & 1 == 0 {
        sink.put(x, ground + 1, z, Block::HAY_BLOCK.default_state);
    } else {
        sink.put(x, ground + 1, z, Block::BARREL.default_state);
    }
}

fn place_loot_pile(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 4, z);
    let mix = (x.wrapping_mul(5) + z).unsigned_abs() % 4;
    sink.put(
        x,
        ground + 1,
        z,
        match mix {
            0 => Block::CHEST.default_state,
            1 => Block::BARREL.default_state,
            2 => Block::CHEST.default_state,
            _ => Block::HAY_BLOCK.default_state,
        },
    );
    if mix == 0 {
        sink.put(x, ground + 2, z, Block::BARREL.default_state);
    } else if mix == 2 {
        sink.put(x, ground + 2, z, Block::HAY_BLOCK.default_state);
    }
}

fn place_beacon(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Beacon);
    foundation(sink, x, ground, ground, z, palette);
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 14, z);
    let (cx, cz) = rect.center();
    let centre = x == cx && z == cz;
    if rect.width() <= 1 && rect.depth() <= 1 {
        for y in ground + 1..=ground + 7 {
            sink.put(x, y, z, palette.cobble);
        }
        sink.put(x, ground + 8, z, Block::CAMPFIRE.default_state);
        return;
    }
    if centre {
        for y in ground + 1..=ground + 8 {
            sink.put(
                x,
                y,
                z,
                if y % 2 == 0 {
                    palette.bricks
                } else {
                    palette.cobble
                },
            );
        }
        sink.put(x, ground + 9, z, Block::GLOWSTONE.default_state);
        sink.put(x, ground + 10, z, Block::CAMPFIRE.default_state);
        return;
    }
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + 4 {
            sink.put(x, y, z, palette.cobble_wall);
        }
        sink.put(x, ground + 5, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 6, z, Block::RED_BANNER.default_state);
        return;
    }
    for y in ground + 1..=ground + 8 {
        sink.put(x, y, z, palette.cobble);
    }
    sink.put(x, ground + 9, z, Block::IRON_BARS.default_state);
    if x == rect.min_x {
        for y in ground + 1..=ground + 8 {
            sink.put(x, y, z, Block::LADDER.default_state);
        }
    }
}

fn place_ford(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.heights.sea_level;
    let water_y = plan.heights.height(x, z).min(sea);
    let depth = plan.heights.water_depth(x, z).max(1);
    let bed = (water_y - depth).max(sink.floor_min() + 2);
    for y in bed..=water_y {
        sink.put(
            x,
            y,
            z,
            if y == water_y {
                palette.path
            } else if (x + z + y) % 3 == 0 {
                palette.mossy
            } else {
                palette.cobble
            },
        );
    }
    if (x + z) % 4 == 0 {
        sink.put(x, water_y + 1, z, palette.cobble_wall);
    }
    clear_above(sink, x, water_y + 2, water_y + 8, z);
}

fn place_weir(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.heights.sea_level;
    let water_y = plan.heights.height(x, z).min(sea);
    let depth = plan.heights.water_depth(x, z).max(1);
    let bed = (water_y - depth).max(sink.floor_min() + 2);
    sink.put(x, bed, z, palette.cobble);
    let post_lo = (water_y - 2).max(bed + 1);
    for y in post_lo..=water_y + 1 {
        sink.put(x, y, z, palette.fence);
    }
    if (x + z) % 2 == 0 {
        sink.put(x, water_y + 1, z, Block::OAK_TRAPDOOR.default_state);
    }
    if (x + z) % 5 == 0 {
        sink.put(x, water_y + 2, z, Block::LANTERN.default_state);
    }
    clear_above(sink, x, water_y + 3, water_y + 8, z);
}

fn place_cut_stone(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::Shipyard) {
        place_timber_stack(sink, plan, x, ground, z, palette);
        return;
    }
    let mix = (x.wrapping_mul(7) + z.wrapping_mul(11)).unsigned_abs();
    let h = 1 + (mix % 4) as i32;
    for y in ground..=ground + h {
        sink.put(
            x,
            y,
            z,
            match mix % 4 {
                0 => palette.bricks,
                1 => palette.mossy_bricks,
                2 => palette.cracked_bricks,
                _ => palette.cobble,
            },
        );
    }
    if mix % 3 == 0 {
        sink.put(
            x,
            ground + h + 1,
            z,
            stair_state(palette.brick_stairs, Dir::South),
        );
        clear_above(sink, x, ground + h + 2, ground + h + 4, z);
    } else {
        clear_above(sink, x, ground + h + 1, ground + h + 4, z);
    }
}

fn place_herb_garden(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    let mix = (x + z * 3).rem_euclid(6);
    if mix == 0 {
        sink.put(x, ground, z, palette.path);
        clear_above(sink, x, ground + 1, ground + 4, z);
        return;
    }
    sink.put(x, ground, z, Block::FARMLAND.default_state);
    match mix {
        1 => sink.put(x, ground + 1, z, Block::OAK_TRAPDOOR.default_state),
        2 => sink.put(x, ground + 1, z, Block::SWEET_BERRY_BUSH.default_state),
        3 => sink.put(x, ground + 1, z, Block::POPPY.default_state),
        4 => sink.put(x, ground + 1, z, Block::DANDELION.default_state),
        _ => sink.put(x, ground + 1, z, Block::FERN.default_state),
    }
    clear_above(sink, x, ground + 2, ground + 6, z);
}

fn place_timber_stack(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::CutStone);
    let y = shipyard_bench_y(plan, x, z).max(ground);
    let (cx, cz) = rect.center();
    let dx = (x - cx).abs();
    let dz = (z - cz).abs();
    let h = if dx + dz == 0 {
        3
    } else if rect.on_edge(x, z) && !rect.is_corner(x, z) {
        2
    } else if rect.is_corner(x, z) {
        1
    } else {
        3
    };
    let stripped = rect.min_x.wrapping_add(rect.min_z) & 1 == 0;
    let log = if stripped {
        Block::STRIPPED_OAK_LOG.default_state
    } else {
        palette.log
    };
    let lo = ground.min(y).max(sink.floor_min() + 2);
    for yy in lo..=y {
        sink.put(x, yy, z, Block::DIRT.default_state);
    }
    clear_above(sink, x, y + 1, y + 8, z);
    for n in 1..=h {
        sink.put(x, y + n, z, log);
    }
}

fn place_maypole(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Maypole);
    let (cx, cz) = rect.center();
    sink.put(x, ground, z, palette.grass);
    clear_above(sink, x, ground + 1, ground + 10, z);
    if x == cx && z == cz {
        for y in ground + 1..=ground + 8 {
            sink.put(x, y, z, palette.log);
        }
        sink.put(x, ground + 9, z, Block::YELLOW_WOOL.default_state);
        return;
    }
    sink.put(x, ground + 1, z, palette.fence);
    let ribbon = match (x + z).rem_euclid(4) {
        0 => Block::RED_WOOL.default_state,
        1 => Block::WHITE_WOOL.default_state,
        2 => Block::YELLOW_WOOL.default_state,
        _ => Block::BLUE_WOOL.default_state,
    };
    sink.put(x, ground + 2, z, ribbon);
    if rect.on_edge(x, z) {
        sink.put(x, ground + 3, z, Block::OAK_FENCE.default_state);
    }
}

fn place_market_cross(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::MarketCross);
    let (cx, cz) = rect.center();
    sink.put(x, ground, z, palette.bricks);
    clear_above(sink, x, ground + 1, ground + 8, z);
    sink.put(x, ground + 1, z, palette.slab);
    if x == cx && z == cz {
        for y in ground + 2..=ground + 5 {
            sink.put(x, y, z, palette.bricks);
        }
        sink.put(x, ground + 6, z, palette.brick_wall);
        sink.put(x, ground + 7, z, Block::LANTERN.default_state);
        return;
    }
    if x == cx || z == cz {
        sink.put(x, ground + 2, z, palette.bricks);
        sink.put(
            x,
            ground + 3,
            z,
            stair_state(palette.brick_stairs, interior::outward(rect, x, z)),
        );
    }
}

fn place_pillory(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Pillory);
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 5, z);
    if plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp) {
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 3, z, Block::IRON_BARS.default_state);
        if rect.is_corner(x, z) || (x + z) % 2 == 0 {
            sink.put(x, ground + 2, z, Block::OAK_TRAPDOOR.default_state);
            sink.put(x, ground + 3, z, Block::IRON_BARS.default_state);
        }
        return;
    }
    if rect.is_corner(x, z) {
        sink.put(x, ground + 1, z, palette.log);
        sink.put(x, ground + 2, z, palette.log);
        return;
    }
    sink.put(x, ground + 1, z, palette.slab);
    sink.put(x, ground + 2, z, palette.fence);
    if rect.on_edge(x, z) {
        sink.put(x, ground + 3, z, palette.log);
    }
}

fn ropewalk_floor(plan: &TownPlan, rect: Rect) -> i32 {
    let mut y = plan.heights.sea_level + 2;
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if plan.occ.kind(x, z) == CellKind::Ropewalk {
                y = y.max(shipyard_bench_y(plan, x, z));
            }
        }
    }
    y
}

fn place_ropewalk(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Ropewalk);
    let y = ropewalk_floor(plan, rect);
    let eaves = y + 4;
    let roof_y = eaves + 1;
    let (cx, cz) = rect.center();
    let along_x = rect.width() >= rect.depth();
    let along = if along_x {
        x - rect.min_x
    } else {
        z - rect.min_z
    };
    let door = if along_x {
        x == rect.min_x && z == cz
    } else {
        z == rect.min_z && x == cx
    };
    let post = rect.is_corner(x, z) || along % 3 == 0;
    sink.put(x, y, z, palette.planks);
    foundation(sink, x, y, ground, z, palette);
    clear_above(sink, x, y + 1, roof_y + 2, z);
    if rect.on_edge(x, z) {
        if post {
            for yy in y + 1..=eaves {
                sink.put(x, yy, z, palette.log);
            }
        } else if door {
            interior::place_door(sink, x, y + 1, z, interior::outward(rect, x, z), false);
            for yy in y + 3..=eaves {
                sink.put(x, yy, z, palette.planks);
            }
        } else {
            sink.put(x, y + 1, z, palette.planks);
            sink.put(x, y + 2, z, Block::GLASS_PANE.default_state);
            for yy in y + 3..=eaves {
                sink.put(x, yy, z, palette.planks);
            }
        }
        sink.put(x, roof_y, z, palette.slab);
        if post {
            sink.put(x, roof_y, z, palette.log);
        }
        return;
    }
    if along % 2 == 0 {
        sink.put(x, y + 1, z, palette.fence);
        sink.put(x, y + 2, z, Block::WHITE_WOOL.default_state);
    }
    sink.put(x, roof_y, z, palette.planks);
    if along % 4 == 0 {
        sink.put(x, roof_y - 1, z, Block::LANTERN.default_state);
    }
}

fn place_slipway(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.heights.sea_level;
    let rect = slip_span(plan, x, z);
    let out = slip_water_dir(plan, rect);
    let deck = slip_deck_y(plan, &rect, x, z, ground, sea);
    let seaward = slip_deck_y(plan, &rect, x + out.dx(), z + out.dz(), ground, sea);
    let lo = ground.min(deck).max(sink.floor_min() + 2);
    for yy in lo..deck {
        sink.put(x, yy, z, palette.bricks);
    }
    if seaward < deck {
        sink.put(x, deck, z, stair_state(palette.brick_stairs, out));
    } else {
        sink.put(x, deck, z, palette.planks);
    }
    clear_above(sink, x, deck + 1, deck + 10, z);
    let rail = match out {
        Dir::North | Dir::South => (x - rect.min_x).min(rect.max_x - x) == 0,
        Dir::East | Dir::West => (z - rect.min_z).min(rect.max_z - z) == 0,
    };
    let along = along_mod(&rect, x, z, out);
    if rail {
        sink.put(x, deck, z, palette.log);
        sink.put(x, deck + 1, z, palette.fence);
    } else if along % 2 == 0 {
        sink.put(x, deck + 1, z, palette.log);
    }
}

fn along_mod(rect: &Rect, x: i32, z: i32, out: Dir) -> i32 {
    match out {
        Dir::South => z - rect.min_z,
        Dir::North => rect.max_z - z,
        Dir::East => x - rect.min_x,
        Dir::West => rect.max_x - x,
    }
}

fn slip_span(plan: &TownPlan, x: i32, z: i32) -> Rect {
    let seed = slip_rect_near(plan, x, z).unwrap_or_else(|| Rect::new(x, z, x, z));
    let search = seed.inflate(20);
    let mut min_x = i32::MAX;
    let mut min_z = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_z = i32::MIN;
    for zz in search.min_z..=search.max_z {
        for xx in search.min_x..=search.max_x {
            if !plan.has_scene(xx, zz, crate::scenes::SceneKind::Shipyard) {
                continue;
            }
            if plan.occ.kind(xx, zz) == CellKind::Slipway {
                min_x = min_x.min(xx);
                min_z = min_z.min(zz);
                max_x = max_x.max(xx);
                max_z = max_z.max(zz);
            }
        }
    }
    if min_x > max_x {
        seed
    } else {
        Rect::new(min_x, min_z, max_x, max_z)
    }
}

fn slip_deck_y(plan: &TownPlan, rect: &Rect, x: i32, z: i32, ground: i32, sea: i32) -> i32 {
    let out = slip_water_dir(plan, *rect);
    let span = match out {
        Dir::North | Dir::South => rect.depth(),
        Dir::East | Dir::West => rect.width(),
    }
    .max(1);
    let from_inland = match out {
        Dir::South => z - rect.min_z,
        Dir::North => rect.max_z - z,
        Dir::East => x - rect.min_x,
        Dir::West => rect.max_x - x,
    }
    .clamp(0, span);
    let inland_h = match out {
        Dir::South => (rect.min_x..=rect.max_x)
            .map(|xx| shipyard_bench_y(plan, xx, rect.min_z))
            .max()
            .unwrap_or(ground),
        Dir::North => (rect.min_x..=rect.max_x)
            .map(|xx| shipyard_bench_y(plan, xx, rect.max_z))
            .max()
            .unwrap_or(ground),
        Dir::East => (rect.min_z..=rect.max_z)
            .map(|zz| shipyard_bench_y(plan, rect.min_x, zz))
            .max()
            .unwrap_or(ground),
        Dir::West => (rect.min_z..=rect.max_z)
            .map(|zz| shipyard_bench_y(plan, rect.max_x, zz))
            .max()
            .unwrap_or(ground),
    }
    .max(sea + 6)
    .min(sea + 7);
    let toe = sea + 1;
    toe + (inland_h - toe) * (span - from_inland) / span
}

fn slip_water_dir(plan: &TownPlan, rect: Rect) -> Dir {
    Dir::ALL
        .iter()
        .copied()
        .max_by_key(|dir| {
            let (cx, cz) = rect.center();
            (1..=6)
                .filter(|step| {
                    let nx = cx + dir.dx() * step;
                    let nz = cz + dir.dz() * step;
                    !plan.heights.is_dry(nx, nz)
                        || matches!(
                            plan.occ.kind(nx, nz),
                            CellKind::Harbor | CellKind::Dock | CellKind::Breakwater
                        )
                })
                .count()
        })
        .unwrap_or(Dir::South)
}

fn slip_rect_near(plan: &TownPlan, x: i32, z: i32) -> Option<Rect> {
    if plan.occ.kind(x, z) == CellKind::Slipway {
        return Some(blob_of(plan, x, z, CellKind::Slipway));
    }
    for step in 1..=8 {
        for dir in Dir::ALL {
            let nx = x + dir.dx() * step;
            let nz = z + dir.dz() * step;
            if plan.occ.kind(nx, nz) == CellKind::Slipway {
                return Some(blob_of(plan, nx, nz, CellKind::Slipway));
            }
        }
    }
    None
}

fn place_sawpit(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Sawpit);
    let (cx, cz) = rect.center();
    let y = shipyard_bench_y(plan, x, z).max(ground);
    foundation(sink, x, y, ground, z, palette);
    sink.put(x, y, z, palette.cobble);
    clear_above(sink, x, y + 1, y + 8, z);
    if rect.on_edge(x, z) {
        sink.put(x, y + 1, z, palette.log);
        sink.put(x, y + 2, z, palette.log);
        if rect.is_corner(x, z) {
            sink.put(x, y + 3, z, palette.fence);
        }
        return;
    }
    if x == cx || z == cz {
        sink.put(x, y + 1, z, palette.log);
        sink.put(x, y + 2, z, palette.log);
        sink.put(x, y + 3, z, Block::OAK_TRAPDOOR.default_state);
        if x == cx && z == cz {
            sink.put(x, y + 4, z, palette.log);
        }
        return;
    }
    sink.put(x, y + 1, z, palette.log);
    sink.put(x, y + 2, z, palette.slab);
}

fn place_motte_bank(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::WatchPost);
    let (cx, cz) = rect.center();
    let dist = (x - cx).abs().max((z - cz).abs());
    let rise = (8 - dist / 2).clamp(4, 8);
    foundation(sink, x, ground + rise, ground, z, palette);
    for y in ground..=ground + rise {
        sink.put(
            x,
            y,
            z,
            if y == ground + rise {
                palette.grass
            } else if (x + z + y) % 3 == 0 {
                palette.cobble
            } else {
                Block::DIRT.default_state
            },
        );
    }
    clear_above(sink, x, ground + rise + 1, ground + rise + 4, z);
    if rect.on_edge(x, z) {
        sink.put(x, ground + rise + 1, z, palette.cobble);
        if (x + z) % 2 == 0 {
            sink.put(x, ground + rise + 2, z, palette.cobble_wall);
        }
    }
}

fn place_wagon(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let blob = blob_of(plan, x, z, CellKind::Wagon);
    sink.put(x, ground, z, palette.path);
    terrace_edge(sink, plan, x, ground, z, palette);
    clear_above(sink, x, ground + 1, ground + 4, z);
    if blob.is_corner(x, z) {
        sink.put(x, ground + 1, z, palette.fence);
        return;
    }
    let war = plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp);
    if war {
        sink.put(
            x,
            ground + 1,
            z,
            if (x + z) % 2 == 0 {
                Block::CHEST.default_state
            } else {
                Block::BARREL.default_state
            },
        );
        sink.put(
            x,
            ground + 2,
            z,
            if (x + z) % 2 == 0 {
                Block::BARREL.default_state
            } else {
                Block::HAY_BLOCK.default_state
            },
        );
    } else {
        sink.put(x, ground + 1, z, Block::OAK_TRAPDOOR.default_state);
    }
    if x == blob.min_x {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
    }
}

pub(crate) fn blob_of(plan: &TownPlan, x: i32, z: i32, kind: CellKind) -> Rect {
    let mut min_x = x;
    let mut max_x = x;
    let mut min_z = z;
    let mut max_z = z;
    while plan.occ.kind(min_x - 1, z) == kind {
        min_x -= 1;
    }
    while plan.occ.kind(max_x + 1, z) == kind {
        max_x += 1;
    }
    while plan.occ.kind(x, min_z - 1) == kind {
        min_z -= 1;
    }
    while plan.occ.kind(x, max_z + 1) == kind {
        max_z += 1;
    }
    for zz in min_z..=max_z {
        while plan.occ.kind(min_x - 1, zz) == kind {
            min_x -= 1;
        }
        while plan.occ.kind(max_x + 1, zz) == kind {
            max_x += 1;
        }
    }
    for xx in min_x..=max_x {
        while plan.occ.kind(xx, min_z - 1) == kind {
            min_z -= 1;
        }
        while plan.occ.kind(xx, max_z + 1) == kind {
            max_z += 1;
        }
    }
    Rect::new(min_x, min_z, max_x, max_z)
}

fn place_ridge_tent(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    war: bool,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold)
        || plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp)
    {
        place_enclosed_tent(sink, plan, x, ground, z, palette, war);
        return;
    }
    sink.put(x, ground, z, palette.path);
    let kind = if war {
        CellKind::WarTent
    } else {
        CellKind::Tent
    };
    let rect = blob_of(plan, x, z, kind);
    let along_x = rect.width() >= rect.depth();
    let (cx, cz) = rect.center();
    let ridge_dist = if along_x {
        (z - cz).abs()
    } else {
        (x - cx).abs()
    };
    let peak = if war { 5 } else { 4 };
    let h = (peak - ridge_dist).max(2);
    let stripe = if along_x { x } else { z };
    let wool = if war {
        if stripe % 2 == 0 {
            Block::RED_WOOL.default_state
        } else {
            Block::BLACK_WOOL.default_state
        }
    } else if stripe % 2 == 0 {
        Block::WHITE_WOOL.default_state
    } else {
        Block::GRAY_WOOL.default_state
    };
    let pole = rect.is_corner(x, z)
        || (along_x && z == cz && (x == rect.min_x || x == rect.max_x))
        || (!along_x && x == cx && (z == rect.min_z || z == rect.max_z));
    if pole {
        for y in ground + 1..=ground + h {
            sink.put(x, y, z, Block::DARK_OAK_FENCE.default_state);
        }
        if war && rect.is_corner(x, z) {
            sink.put(x, ground + h + 1, z, Block::BLACK_BANNER.default_state);
            if plan
                .scene_at(x, z)
                .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::SiegeCamp)
            {
                sink.put(x, ground + h + 2, z, Block::RED_BANNER.default_state);
            }
        }
    }
    for y in ground + 1..=ground + h {
        if pole && y < ground + h {
            continue;
        }
        sink.put(x, y, z, wool);
    }
    let interior = ridge_dist == 0 && !rect.on_edge(x, z);
    if interior {
        if war {
            sink.put(x, ground + 1, z, Block::CHEST.default_state);
        } else {
            sink.put(x, ground + 1, z, Block::WHITE_BED.default_state);
        }
        sink.put(x, ground + 2, z, wool);
    }
}

fn place_cage(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.cobble);
    let rect = blob_of(plan, x, z, CellKind::Cage);
    if plan.has_scene(x, z, crate::scenes::SceneKind::HuntingLodge) {
        place_kennel(sink, rect, x, ground, z, palette);
        return;
    }
    if plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold) {
        place_stronghold_dungeon(sink, plan, rect, x, ground, z, palette);
        return;
    }
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + 3 {
            sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
        }
    } else if rect.on_edge(x, z) {
        for y in ground + 1..=ground + 3 {
            sink.put(x, y, z, Block::IRON_BARS.default_state);
        }
    } else {
        clear_above(sink, x, ground + 1, ground + 2, z);
        sink.put(x, ground + 1, z, Block::IRON_CHAIN.default_state);
    }
    sink.put(x, ground + 4, z, Block::IRON_BARS.default_state);
}

fn place_kennel(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.path);
    clear_above(sink, x, ground + 1, ground + 5, z);
    if rect.is_corner(x, z) {
        sink.put(x, ground + 1, z, palette.log);
        sink.put(x, ground + 2, z, palette.log);
        sink.put(x, ground + 3, z, palette.slab);
        return;
    }
    if rect.on_edge(x, z) {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
        sink.put(x, ground + 3, z, palette.slab);
        return;
    }
    sink.put(x, ground + 1, z, Block::HAY_BLOCK.default_state);
    if (x + z) % 2 == 0 {
        sink.put(x, ground + 2, z, palette.slab);
    }
}

fn place_palisade_gate(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::TollBridge) {
        let y = ground.max(plan.heights.sea_level) + 3;
        for yy in ground.min(plan.heights.sea_level).max(sink.floor_min() + 2)..=y {
            sink.put(x, yy, z, palette.bricks);
        }
        sink.put(x, y + 1, z, palette.brick_wall);
        sink.put(x, y + 2, z, palette.brick_wall);
        if (x + z) % 2 == 0 {
            sink.put(x, y + 3, z, Block::LANTERN.default_state);
        }
        return;
    }
    sink.put(x, ground, z, palette.path);
    let rect = blob_of(plan, x, z, CellKind::PalisadeGate);
    let (cx, cz) = rect.center();
    let stronghold = plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold);
    let war_camp = plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp);
    if war_camp {
        let end = x != cx || z != cz;
        if end {
            for y in ground + 1..=ground + 5 {
                sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
            }
            sink.put(x, ground + 6, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, ground + 7, z, Block::BLACK_BANNER.default_state);
        } else {
            clear_above(sink, x, ground + 1, ground + 4, z);
        }
        sink.put(x, ground + 5, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, ground + 6, z, Block::DARK_OAK_SLAB.default_state);
        return;
    }
    if x == cx && z == cz {
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE_GATE.default_state);
        clear_above(sink, x, ground + 2, ground + 5, z);
        if stronghold {
            sink.put(x, ground + 6, z, Block::DARK_OAK_LOG.default_state);
            sink.put(x, ground + 7, z, Block::DARK_OAK_SLAB.default_state);
        }
    } else {
        for y in ground + 1..=ground + 6 {
            sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
        }
        sink.put(x, ground + 7, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 8, z, Block::BLACK_BANNER.default_state);
        if stronghold {
            sink.put(x, ground + 6, z, Block::DARK_OAK_LOG.default_state);
        }
    }
}

fn treb_counterweight_at_min(plan: &TownPlan, rect: Rect, along_x: bool) -> bool {
    let (ax, az) = if along_x {
        (rect.min_x, (rect.min_z + rect.max_z) / 2)
    } else {
        ((rect.min_x + rect.max_x) / 2, rect.min_z)
    };
    let (bx, bz) = if along_x {
        (rect.max_x, (rect.min_z + rect.max_z) / 2)
    } else {
        ((rect.min_x + rect.max_x) / 2, rect.max_z)
    };
    treb_palisade_dist(plan, ax, az) <= treb_palisade_dist(plan, bx, bz)
}

fn treb_palisade_dist(plan: &TownPlan, x: i32, z: i32) -> i32 {
    let mut best = 64;
    for dz in -16..=16 {
        for dx in -16..=16 {
            if matches!(
                plan.occ.kind(x + dx, z + dz),
                CellKind::Palisade | CellKind::PalisadeGate | CellKind::PalisadeWalk
            ) {
                best = best.min(dx.abs().max(dz.abs()));
            }
        }
    }
    best
}

fn place_trebuchet(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.cobble);
    let footing = sink.floor_min().max(ground - 16);
    for y in footing..ground {
        sink.put(x, y, z, palette.cobble);
    }
    clear_above(sink, x, ground + 1, ground + 12, z);
    if plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold) {
        place_ballista_frame(sink, plan, x, ground, z, palette);
        return;
    }
    let rect = blob_of(plan, x, z, CellKind::SiegeTreb);
    let along_x = rect.width() >= rect.depth();
    let span = if along_x { rect.width() } else { rect.depth() };
    let across = if along_x { rect.depth() } else { rect.width() };
    let t_from_min = if along_x {
        x - rect.min_x
    } else {
        z - rect.min_z
    };
    let t = if treb_counterweight_at_min(plan, rect, along_x) {
        t_from_min
    } else {
        span - 1 - t_from_min
    };
    let a = if along_x {
        z - rect.min_z
    } else {
        x - rect.min_x
    };
    let a_mid = across / 2;
    let pivot = (span / 3).clamp(2, (span - 4).max(2));
    let mast = ground + 8;
    let log = Block::DARK_OAK_LOG.default_state;
    let on_leg = a == 0 || a == across - 1;
    let on_keel = a == a_mid;
    if on_leg && (t - pivot).abs() <= 1 {
        let h = mast - (t - pivot).abs() * 2;
        for y in ground + 1..=h {
            sink.put(x, y, z, log);
        }
    }
    if on_keel {
        sink.put(x, mast, z, log);
        if t == pivot {
            for y in ground + 1..=mast + 2 {
                sink.put(x, y, z, log);
            }
            sink.put(x, mast + 3, z, Block::LANTERN.default_state);
        } else if t <= 1 {
            for y in (mast - 3)..mast {
                sink.put(x, y, z, palette.cobble);
            }
            sink.put(x, mast - 4, z, palette.planks);
            sink.put(x, mast + 1, z, palette.planks);
        } else if t >= span - 2 {
            sink.put(x, mast + 1, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, mast + 2, z, Block::DARK_OAK_FENCE.default_state);
            for dy in 1..=4 {
                sink.put(x, mast - dy, z, Block::DARK_OAK_FENCE.default_state);
            }
            sink.put(x, mast - 5, z, palette.cobble);
            for y in ground + 1..mast - 5 {
                sink.put(x, y, z, palette.cobble);
            }
        } else if t > pivot {
            sink.put(x, mast + 1, z, log);
        } else {
            sink.put(x, mast - 1, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, mast - 2, z, Block::DARK_OAK_FENCE.default_state);
        }
    }
}

fn place_ram(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.path);
    let rect = blob_of(plan, x, z, CellKind::SiegeRam);
    let along_x = rect.width() >= rect.depth();
    let (cx, cz) = rect.center();
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + 4 {
            sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
        }
        sink.put(x, ground + 5, z, Block::DARK_OAK_SLAB.default_state);
    } else if rect.on_edge(x, z) {
        sink.put(x, ground + 4, z, Block::DARK_OAK_SLAB.default_state);
        sink.put(x, ground + 5, z, Block::DARK_OAK_PLANKS.default_state);
    }
    let on_beam = if along_x { z == cz } else { x == cx };
    if on_beam && !rect.on_edge(x, z) {
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::STRIPPED_DARK_OAK_LOG.default_state);
        sink.put(x, ground + 3, z, Block::DARK_OAK_SLAB.default_state);
    }
}

fn place_siege_ladder(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground, z, palette.path);
    sink.put(x, ground + 1, z, Block::DARK_OAK_LOG.default_state);
    for y in ground + 2..=ground + 6 {
        sink.put(x, y, z, Block::LADDER.default_state);
    }
    sink.put(x, ground + 7, z, Block::DARK_OAK_FENCE.default_state);
}

const MILL_BLADE_LEN: i32 = 10;

fn mill_floor(plan: &TownPlan, mill: &Lot) -> i32 {
    let (cx, cz) = mill.rect.center();
    lot_stamp_floor(plan, mill, cx, cz)
}

fn mill_hub_y(floor: i32) -> i32 {
    floor + 18
}

fn on_mill_blade(dx: i32, dz: i32) -> bool {
    if dx == 0 || dz == 0 {
        return false;
    }
    let dist = dx.abs().max(dz.abs());
    (1..=MILL_BLADE_LEN).contains(&dist) && (dx.abs() - dz.abs()).abs() <= 1
}

pub(crate) fn mill_owns_sail(lots: &[Lot], mill: &Lot, x: i32, z: i32) -> bool {
    let (cx, cz) = mill.rect.center();
    let dist = (x - cx).abs() + (z - cz).abs();
    lots.iter().all(|lot| {
        if lot.id == mill.id || lot.kind != BuildingKind::Windmill {
            true
        } else {
            let (ox, oz) = lot.rect.center();
            (x - ox).abs() + (z - oz).abs() > dist
        }
    })
}

fn in_mill_disc(plan: &TownPlan, x: i32, z: i32) -> bool {
    plan.lots.iter().any(|lot| {
        if lot.kind != BuildingKind::Windmill {
            return false;
        }
        let (cx, cz) = lot.rect.center();
        let dx = x - cx;
        let dz = z - cz;
        dx * dx + dz * dz <= crate::scenes::MILL_SAIL_RADIUS * crate::scenes::MILL_SAIL_RADIUS
    })
}

pub(crate) fn nearest_mill(plan: &TownPlan, x: i32, z: i32) -> Option<&Lot> {
    plan.lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Windmill)
        .min_by_key(|lot| {
            let (cx, cz) = lot.rect.center();
            (cx - x).abs() + (cz - z).abs()
        })
}

fn place_mill_blades(sink: &mut impl BlockSink, x: i32, z: i32, cx: i32, cz: i32, floor: i32) {
    let dx = x - cx;
    let dz = z - cz;
    let hub_y = mill_hub_y(floor);
    if dx == 0 && dz == 0 {
        sink.put(x, hub_y - 1, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, hub_y, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, hub_y + 1, z, Block::DARK_OAK_LOG.default_state);
        return;
    }
    if !on_mill_blade(dx, dz) {
        return;
    }
    sink.put(x, hub_y, z, Block::OAK_LOG.default_state);
    if dx.abs() != dz.abs() {
        sink.put(x, hub_y - 1, z, Block::OAK_LOG.default_state);
        sink.put(x, hub_y + 1, z, Block::OAK_LOG.default_state);
        return;
    }
    let dist = dx.abs();
    for dy in -3i32..=3 {
        if dy == 0 {
            continue;
        }
        let frame = dy.abs() == 3 || dy.abs() == 1;
        sink.put(
            x,
            hub_y + dy,
            z,
            if frame {
                Block::OAK_TRAPDOOR.default_state
            } else {
                Block::WHITE_WOOL.default_state
            },
        );
    }
    if dist >= 9 {
        sink.put(x, hub_y + 4, z, Block::WHITE_BANNER.default_state);
    }
}

fn place_wind_sail(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.grass);
    clear_above(sink, x, ground + 1, ground + 32, z);
    let Some(mill) = nearest_mill(plan, x, z) else {
        return;
    };
    let (cx, cz) = mill.rect.center();
    place_mill_blades(sink, x, z, cx, cz, mill_floor(plan, mill));
}

fn place_arcade(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.path);
    let court = Dir::ALL.iter().any(|dir| {
        matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::Green | CellKind::Plaza | CellKind::Fountain | CellKind::Well
        )
    });
    let pillar = (x + z) % 2 == 0;
    if court {
        if pillar {
            for y in ground + 1..=ground + 3 {
                sink.put(x, y, z, palette.bricks);
            }
        } else {
            clear_above(sink, x, ground + 1, ground + 2, z);
            sink.put(
                x,
                ground + 3,
                z,
                stair_state(palette.brick_stairs, Dir::South),
            );
        }
    } else {
        for y in ground + 1..=ground + 3 {
            sink.put(x, y, z, palette.bricks);
        }
    }
    sink.put(x, ground + 4, z, palette.brick_wall);
    sink.put(x, ground + 5, z, palette.slab);
}

fn place_lychgate(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.path);
    let rect = blob_of(plan, x, z, CellKind::Lychgate);
    if rect.is_corner(x, z) || (rect.on_edge(x, z) && (x == rect.min_x || x == rect.max_x)) {
        for y in ground + 1..=ground + 3 {
            sink.put(x, y, z, palette.log);
        }
        sink.put(x, ground + 4, z, stair_state(palette.roof, Dir::South));
    } else {
        sink.put(x, ground + 1, z, Block::OAK_FENCE_GATE.default_state);
        clear_above(sink, x, ground + 2, ground + 3, z);
        sink.put(x, ground + 4, z, palette.planks);
    }
    sink.put(x, ground + 5, z, palette.roof_slab);
}

fn place_fortress_keep(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if let Some(layout) = crate::fortress::layout_for_plan(plan, x, z)
        && layout.keep.contains(x, z)
    {
        place_shaped_tower(sink, plan, layout.keep, x, ground, z, palette);
        return;
    }
    let rect = blob_of(plan, x, z, CellKind::FortressKeep);
    let mut keep_floor = clamped_ridge(plan, rect, ground);
    if plan.has_scene(x, z, crate::scenes::SceneKind::Manor) {
        keep_floor = (keep_floor + 5).clamp(ground - MAX_CUT, ground + MAX_CUT_FILL);
    }
    place_gabled(sink, rect, x, keep_floor, ground, z, palette, 10, true);
    let roof_y = desert_room_roof_y(palette, keep_floor, 10, rect, x, z);
    interior::furnish_hall(sink, rect, x, keep_floor, z, roof_y, palette);
}

fn place_fortress_room(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    kind: CellKind,
    wall_h: i32,
) {
    let rect = blob_of(plan, x, z, kind);
    let floor = clamped_ridge(plan, rect, ground);
    place_gabled(sink, rect, x, floor, ground, z, palette, wall_h, true);
    let roof_y = desert_room_roof_y(palette, floor, wall_h, rect, x, z);
    match kind {
        CellKind::FortressHall => {
            interior::furnish_hall(sink, rect, x, floor, z, roof_y, palette);
        }
        CellKind::FortressChapel => {
            interior::furnish_chapel(sink, rect, x, floor, z, roof_y, palette, true);
        }
        CellKind::FortressKitchen => {
            interior::furnish_kitchen(sink, rect, x, floor, z, roof_y, palette);
        }
        CellKind::FortressBarracks => {
            interior::furnish_barracks(sink, rect, x, floor, z, roof_y, palette);
        }
        CellKind::FortressArmoury => {
            interior::furnish_armoury(sink, rect, x, floor, z, roof_y, palette);
        }
        _ => {}
    }
}

fn place_fortress_gatehouse(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let Some(layout) = crate::fortress::layout_for_plan(plan, x, z) else {
        place_curtain(sink, plan, x, floor, ground, z, palette, 12, true);
        return;
    };
    let (cx, cz) = layout.gate;
    let passage = match layout.gate_dir {
        Dir::North | Dir::South => (x - cx).abs() <= 1,
        Dir::East | Dir::West => (z - cz).abs() <= 1,
    };
    if passage {
        sink.put(x, floor, z, palette.path);
        clear_above(sink, x, floor + 1, floor + 4, z);
        sink.put(x, floor + 1, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 2, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 3, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 4, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 5, z, palette.masonry(2));
        sink.put(x, floor + 6, z, palette.planks);
        interior::furnish_winch(sink, x, floor, z, x == cx && z == cz);
        sink.put(x, floor + 11, z, palette.planks);
        sink.put(x, floor + 12, z, palette.masonry(2));
        sink.put(x, floor + 13, z, palette.brick_wall);
        return;
    }
    for y in floor..=floor + 12 {
        sink.put(x, y, z, palette.masonry(((x + y) as u8) & 15));
    }
    if ((x + z) & 1) == 0 {
        sink.put(x, floor + 13, z, palette.masonry(1));
        sink.put(x, floor + 14, z, palette.brick_wall);
    }
}

fn place_fortress_barbican(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if let Some(layout) = crate::fortress::layout_for_plan(plan, x, z) {
        let spec = TowerSpec {
            cx: layout.barbican.center().0,
            cz: layout.barbican.center().1,
            radius: 4,
            height: 12,
            shape: TowerShape::DShape {
                flat: layout.gate_dir.opposite(),
            },
            roof: RoofKind::Crenellated,
            inner: false,
        };
        if spec.contains(x, z) {
            place_shaped_tower(sink, plan, spec, x, ground, z, palette);
            return;
        }
    }
    foundation(sink, x, floor, ground, z, palette);
    for y in floor..=floor + 8 {
        sink.put(x, y, z, palette.masonry(3));
    }
    if ((x + z) & 1) == 0 {
        sink.put(x, floor + 9, z, palette.brick_wall);
    }
}

fn carve_fortress_mine(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _ground: i32,
    z: i32,
    palette: &Palette,
) {
    let Some(layout) = crate::fortress::layout_for_plan(plan, x, z) else {
        return;
    };
    if !layout.tunnel_at(x, z) {
        return;
    }
    let floor = layout.tunnel_y.max(sink.floor_min() + 4);
    let roof = floor + 3;
    sink.put(x, floor, z, palette.cobble);
    clear_above(sink, x, floor + 1, roof, z);
    sink.put(x, roof, z, palette.andesite);
    let inward = layout.gate_dir.opposite();
    let (ax, az) = layout.adit.center();
    let along = inward.dx() * (x - ax) + inward.dz() * (z - az);
    let across = inward.dz() * (x - ax) - inward.dx() * (z - az);
    let doorway = Dir::ALL.iter().any(|dir| {
        let nx = x + dir.dx();
        let nz = z + dir.dz();
        if !layout.tunnel_at(nx, nz) {
            return false;
        }
        let nacross = inward.dz() * (nx - ax) - inward.dx() * (nz - az);
        nacross.abs() > 1
    });
    let post = along >= 0 && across.abs() == 1 && !doorway;
    let wall_dir = Dir::ALL
        .iter()
        .copied()
        .find(|dir| !layout.tunnel_at(x + dir.dx(), z + dir.dz()));
    if post {
        sink.put(x, floor + 1, z, Block::OAK_LOG.default_state);
        sink.put(x, floor + 2, z, Block::OAK_LOG.default_state);
        let ore = match (x + z).rem_euclid(7) {
            0 => Block::IRON_ORE.default_state,
            1 => Block::COPPER_ORE.default_state,
            2 => Block::COAL_ORE.default_state,
            3 => Block::DEEPSLATE_IRON_ORE.default_state,
            _ => palette.andesite,
        };
        if (x + z).rem_euclid(2) == 0 {
            sink.put(x, floor + 1, z, ore);
        }
    } else {
        sink.put(x, floor + 1, z, Block::RAIL.default_state);
        let lantern_here = (x + z).rem_euclid(6) == 0;
        if lantern_here {
            sink.put(x, floor + 2, z, hanging_lantern_state());
        } else if (x + z).rem_euclid(4) == 0
            && let Some(dir) = wall_dir.or_else(|| {
                Dir::ALL.iter().copied().find(|dir| {
                    layout.tunnel_at(x + dir.dx(), z + dir.dz())
                        && Dir::ALL.iter().any(|side| {
                            !layout.tunnel_at(x + dir.dx() + side.dx(), z + dir.dz() + side.dz())
                        })
                })
            })
        {
            sink.put(x, floor + 2, z, wall_torch_state(dir));
        }
    }
}

fn place_fortress_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if let Some(layout) = crate::fortress::layout_for_plan(plan, x, z)
        && let Some(crate::fortress::FortressFeature::Tower(spec)) = layout.feature_at(x, z)
    {
        place_shaped_tower(sink, plan, spec, x, ground, z, palette);
        return;
    }
    foundation(sink, x, floor, ground, z, palette);
    let rect = blob_of(plan, x, z, CellKind::FortressTower);
    let top = floor + 14;
    if rect.on_edge(x, z) {
        for y in floor..=top {
            sink.put(
                x,
                y,
                z,
                if y <= floor + 2 {
                    palette.cobble
                } else {
                    palette.masonry(((x + y) as u8) & 15)
                },
            );
        }
        if !rect.is_corner(x, z) && (x + z) % 3 == 0 {
            sink.put(x, floor + 5, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 9, z, Block::IRON_BARS.default_state);
        }
        if ((x + z) & 1) == 0 {
            sink.put(x, top + 1, z, palette.masonry(2));
            sink.put(x, top + 2, z, palette.brick_wall);
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, palette.planks);
        sink.put(x, floor + 4, z, palette.planks);
        sink.put(x, floor + 8, z, palette.planks);
        sink.put(x, top, z, palette.path);
        if x == rect.center().0 && z == rect.center().1 {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 5, z, Block::LADDER.default_state);
            sink.put(x, floor + 9, z, Block::LADDER.default_state);
        }
    }
}

fn place_ruin(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, ground, ground, z, palette);
    let mix = (x.wrapping_mul(13) + z.wrapping_mul(7) + plan.seed as i32).unsigned_abs();
    let edge = Dir::ALL
        .iter()
        .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::Ruin);
    if edge && mix % 5 != 0 {
        let h = 2 + (mix % 4) as i32;
        for y in ground..=ground + h {
            sink.put(
                x,
                y,
                z,
                if mix % 3 == 0 {
                    palette.mossy
                } else {
                    palette.cobble
                },
            );
        }
        if mix % 7 == 0 {
            sink.put(x, ground + h + 1, z, Block::VINE.default_state);
        }
    } else {
        sink.put(x, ground, z, palette.grass);
        if mix % 11 == 0 {
            sink.put(x, ground + 1, z, palette.cobble);
        }
    }
}

fn scatter_mix(x: i32, z: i32, seed: u64) -> u32 {
    let mut n = (x as u32).wrapping_mul(0x9E37_79B9)
        ^ (z as u32).rotate_left(11).wrapping_mul(0x85EB_CA6B)
        ^ (seed as u32).wrapping_mul(0xC2B2_AE35);
    n ^= n >> 16;
    n = n.wrapping_mul(0x7FEB_352D);
    n ^= n >> 15;
    n
}

fn ruin_mix_block(palette: &Palette, mix: u32) -> &'static BlockState {
    match mix % 9 {
        0 => palette.mossy,
        1 => palette.mossy_bricks,
        2 => palette.andesite,
        3 => palette.cracked_bricks,
        4 => Block::TUFF.default_state,
        5 => Block::COBBLED_DEEPSLATE.default_state,
        6 => palette.bricks,
        _ => palette.cobble,
    }
}

fn place_abbey_ruin(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, ground, ground, z, palette);
    let blob = blob_of(plan, x, z, CellKind::Ruin);
    let mix = (x.wrapping_mul(13) + z.wrapping_mul(7) + plan.seed as i32).unsigned_abs();
    let stone = ruin_mix_block(palette, mix);
    let wide = blob.width();
    let deep = blob.depth();
    if wide <= 2 && deep <= 2 {
        let h = 3 + (mix % 6) as i32;
        for y in ground..=ground + h {
            sink.put(x, y, z, stone);
        }
        if mix % 3 == 0 {
            sink.put(x, ground + h + 1, z, Block::VINE.default_state);
        }
        clear_above(sink, x, ground + h + 2, ground + 20, z);
        return;
    }
    let tower = wide <= 6 && deep <= 6;
    let gable_x = wide >= deep;
    let west = x == blob.min_x;
    let north = z == blob.min_z;
    let gable = if gable_x {
        west || x == blob.max_x
    } else {
        north || z == blob.max_z
    };
    let along = if gable_x {
        z - blob.min_z
    } else {
        x - blob.min_x
    };
    let span = if gable_x { deep } else { wide };
    let mid = span / 2;
    let from_mid = (along - mid).abs();
    let intact = (gable_x && west) || (!gable_x && north);
    let peak = if tower {
        9
    } else if intact {
        16
    } else {
        11
    };
    let h = if tower {
        (6 + (mix % 4) as i32).max((peak - from_mid * 2).clamp(6, 9))
    } else if gable {
        (peak - from_mid * 2).max(5)
    } else {
        4 + (mix % 5) as i32
    };
    if !gable && !tower && mix % 7 == 0 {
        sink.put(x, ground, z, palette.mossy);
        if mix % 2 == 0 {
            sink.put(x, ground + 1, z, palette.cobble);
        }
        clear_above(sink, x, ground + 2, ground + 20, z);
        return;
    }
    for y in ground..=ground + h {
        let window = gable && !tower && intact && from_mid <= 2;
        let opening = window
            && match from_mid {
                0 => y >= ground + 4 && y <= ground + h - 3,
                1 => y >= ground + 5 && y <= ground + h - 5,
                _ => y >= ground + 8 && y <= ground + h - 7,
            };
        if opening {
            if from_mid == 0 && (y - ground) % 3 == 0 {
                sink.put(x, y, z, Block::IRON_BARS.default_state);
            } else {
                sink.put(x, y, z, Block::AIR.default_state);
            }
        } else {
            sink.put(x, y, z, stone);
        }
    }
    if mix % 2 == 0 {
        sink.put(x, ground + h + 1, z, Block::VINE.default_state);
    } else if mix % 5 == 0 {
        sink.put(x, ground + h + 1, z, palette.brick_wall);
    }
    clear_above(sink, x, ground + h + 2, ground + 22, z);
}

fn place_castle_ruin_mass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, ground, ground, z, palette);
    let blob = blob_of(plan, x, z, CellKind::Ruin);
    let mix = (x.wrapping_mul(11) + z.wrapping_mul(17) + plan.seed as i32).unsigned_abs();
    let stone = ruin_mix_block(palette, mix);
    let keep = blob.width() <= 9 && blob.depth() <= 9;
    let corner = blob.is_corner(x, z);
    let h = if !keep && mix % 8 == 0 {
        3
    } else if keep || corner {
        8 + (mix % 4) as i32
    } else {
        5 + (mix % 4) as i32
    };
    for y in ground..=ground + h {
        sink.put(x, y, z, stone);
    }
    if (x + z) % 2 == 0 {
        sink.put(x, ground + h + 1, z, palette.brick_wall);
    }
    if mix % 3 == 0 {
        sink.put(x, ground + h + 1, z, Block::VINE.default_state);
    }
    if mix % 11 == 0 {
        sink.put(x, ground + 1, z, Block::IRON_BARS.default_state);
    }
    clear_above(sink, x, ground + h + 2, ground + 18, z);
}

fn place_abbey_arcade(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground, z, palette.path);
    let mix = (x.wrapping_mul(9) + z.wrapping_mul(5)).unsigned_abs();
    let h = 3 + (mix % 6) as i32;
    let stone = ruin_mix_block(palette, mix);
    for y in ground + 1..=ground + h {
        sink.put(x, y, z, stone);
    }
    if mix % 2 == 0 {
        sink.put(x, ground + h + 1, z, Block::VINE.default_state);
    }
    clear_above(sink, x, ground + h + 2, ground + 12, z);
}

fn place_abbey_floor(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    let mix = (x.wrapping_mul(17) + z.wrapping_mul(31)).unsigned_abs();
    sink.put(
        x,
        ground,
        z,
        match mix % 7 {
            0 | 1 => palette.mossy,
            2 => palette.cobble,
            3 => Block::COARSE_DIRT.default_state,
            _ => palette.grass,
        },
    );
    clear_above(sink, x, ground + 1, ground + 16, z);
    match mix % 11 {
        0 => sink.put(x, ground + 1, z, palette.cobble),
        1 => sink.put(x, ground + 1, z, palette.mossy),
        2 => {
            sink.put(x, ground + 1, z, Block::VINE.default_state);
            sink.put(x, ground + 2, z, Block::VINE.default_state);
        }
        3 => sink.put(x, ground + 1, z, Block::FERN.default_state),
        _ => {}
    }
}

fn place_enclosed_tent(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    war: bool,
) {
    let kind = if war {
        CellKind::WarTent
    } else {
        CellKind::Tent
    };
    let rect = blob_of(plan, x, z, kind);
    let wall_h = if war { 5 } else { 4 };
    let eaves = ground + wall_h;
    let pitch = 1;
    let (roof_y, _) = gable_roof_y_pitch(rect, x, z, eaves, 0, pitch);
    sink.put(x, ground, z, Block::DARK_OAK_PLANKS.default_state);
    let stripe = if rect.width() >= rect.depth() { x } else { z };
    let wool = if war {
        if stripe % 2 == 0 {
            Block::RED_WOOL.default_state
        } else {
            Block::BLACK_WOOL.default_state
        }
    } else if stripe % 2 == 0 {
        Block::GRAY_WOOL.default_state
    } else {
        Block::BLACK_WOOL.default_state
    };
    let pole = rect.is_corner(x, z);
    if rect.on_edge(x, z) {
        if pole {
            for y in ground + 1..=roof_y + 1 {
                sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
            }
            sink.put(
                x,
                roof_y + 2,
                z,
                if war {
                    Block::BLACK_BANNER.default_state
                } else {
                    Block::GRAY_BANNER.default_state
                },
            );
        } else {
            for y in ground + 1..roof_y {
                sink.put(x, y, z, wool);
            }
        }
        if interior::gable_door_at(rect, x, z) {
            interior::place_door(sink, x, ground + 1, z, interior::outward(rect, x, z), true);
        }
    } else {
        clear_above(sink, x, ground + 1, roof_y - 1, z);
        let (cx, cz) = rect.center();
        if plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp) {
            let ix = x - (rect.min_x + 1);
            let iz = z - (rect.min_z + 1);
            match (ix, iz) {
                (0, 0) => sink.put(x, ground + 1, z, Block::WHITE_BED.default_state),
                (1, 0) => sink.put(x, ground + 1, z, Block::CHEST.default_state),
                (0, 1) => sink.put(x, ground + 1, z, Block::BARREL.default_state),
                _ => sink.put(x, ground + 1, z, Block::BARREL.default_state),
            }
            sink.put(
                x,
                roof_y.saturating_sub(1).max(ground + 2),
                z,
                Block::LANTERN.default_state,
            );
        } else if x == cx && z == cz {
            sink.put(
                x,
                ground + 1,
                z,
                if war {
                    Block::CHEST.default_state
                } else {
                    Block::RED_BED.default_state
                },
            );
            sink.put(x, roof_y - 1, z, Block::LANTERN.default_state);
        } else if war && (x + z) % 3 == 0 {
            sink.put(x, ground + 1, z, Block::BARREL.default_state);
        } else if !war && (x + z) % 4 == 0 {
            sink.put(x, ground + 1, z, Block::WHITE_BED.default_state);
        }
    }
    write_pitched_roof(
        sink,
        rect,
        x,
        eaves,
        z,
        palette,
        0,
        pitch,
        &Block::DARK_OAK_STAIRS,
        Block::DARK_OAK_SLAB.default_state,
        wool,
    );
}

fn place_stronghold_palisade(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32) {
    let mix = (x.wrapping_mul(5) + z.wrapping_mul(11)).unsigned_abs();
    let base = if mix % 3 == 0 {
        Block::COBBLED_DEEPSLATE.default_state
    } else {
        Block::DARK_OAK_LOG.default_state
    };
    sink.put(x, ground, z, Block::COBBLED_DEEPSLATE.default_state);
    for y in ground + 1..=ground + 6 {
        sink.put(
            x,
            y,
            z,
            if y <= ground + 2 && mix % 2 == 0 {
                Block::DEEPSLATE_BRICKS.default_state
            } else {
                base
            },
        );
    }
    sink.put(x, ground + 7, z, Block::DARK_OAK_FENCE.default_state);
    if mix % 7 == 0 {
        sink.put(x, ground + 8, z, Block::BLACK_BANNER.default_state);
    } else if mix % 5 == 0 {
        sink.put(x, ground + 8, z, Block::RED_BANNER.default_state);
    }
}

fn place_stronghold_dungeon(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    rect: Rect,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.cobble);
    let mut eaves = ground + 5;
    for zz in rect.min_z..=rect.max_z {
        for xx in rect.min_x..=rect.max_x {
            eaves = eaves.max(plan.heights.height(xx, zz) + 5);
        }
    }
    if rect.is_corner(x, z) {
        for y in ground + 1..=eaves {
            sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
        }
        sink.put(x, eaves + 1, z, Block::DARK_OAK_SLAB.default_state);
        sink.put(x, eaves + 2, z, Block::BLACK_BANNER.default_state);
        return;
    }
    if rect.on_edge(x, z) {
        for y in ground + 1..=eaves {
            sink.put(x, y, z, Block::IRON_BARS.default_state);
        }
        sink.put(x, eaves + 1, z, Block::DARK_OAK_SLAB.default_state);
        return;
    }
    clear_above(sink, x, ground + 1, eaves, z);
    sink.put(x, eaves + 1, z, Block::DARK_OAK_PLANKS.default_state);
    let (cx, cz) = rect.center();
    if x == cx && z == cz {
        sink.put(x, ground + 1, z, Block::IRON_CHAIN.default_state);
        sink.put(x, eaves, z, Block::LANTERN.default_state);
        for y in ground + 2..eaves {
            sink.put(x, y, z, Block::IRON_CHAIN.default_state);
        }
    } else if (x + z) % 2 == 0 {
        sink.put(x, ground + 1, z, Block::WHITE_BED.default_state);
    } else {
        sink.put(x, ground + 1, z, Block::COBWEB.default_state);
    }
}

fn place_ballista_frame(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::SiegeTreb);
    let along_x = rect.width() >= rect.depth();
    let (cx, cz) = rect.center();
    let log = Block::DARK_OAK_LOG.default_state;
    sink.put(x, ground, z, palette.cobble);
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + 5 {
            sink.put(x, y, z, log);
        }
        sink.put(x, ground + 6, z, Block::DARK_OAK_SLAB.default_state);
        return;
    }
    let on_keel = if along_x { z == cz } else { x == cx };
    let on_cross = if along_x { x == cx } else { z == cz };
    if on_keel {
        sink.put(x, ground + 3, z, log);
        sink.put(x, ground + 4, z, log);
        if on_cross {
            for y in ground + 1..=ground + 7 {
                sink.put(x, y, z, log);
            }
            sink.put(x, ground + 8, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, ground + 9, z, Block::DARK_OAK_FENCE.default_state);
        }
    } else if on_cross {
        sink.put(x, ground + 5, z, log);
        sink.put(x, ground + 6, z, Block::DARK_OAK_FENCE.default_state);
    } else if rect.on_edge(x, z) {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
    }
}

fn place_war_tower(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let top = floor + crate::scenes::WAR_TOWER_H;
    let edge = r.on_edge(x, z);
    let (cx, cz) = r.center();
    let mix = (x.wrapping_mul(5) + z + floor) as u8;
    if edge {
        for y in ground.min(floor)..=top {
            sink.put(
                x,
                y,
                z,
                if r.is_corner(x, z) || y <= floor + 3 {
                    Block::DARK_OAK_LOG.default_state
                } else if y >= top - 3 {
                    Block::DARK_OAK_PLANKS.default_state
                } else if y % 4 == 0 {
                    Block::DEEPSLATE_BRICKS.default_state
                } else {
                    palette.masonry(mix)
                },
            );
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && (x + z) % 3 == 0 {
            sink.put(x, floor + 6, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 12, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 18, z, Block::IRON_BARS.default_state);
        }
        sink.put(x, top + 1, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, top + 2, z, Block::DARK_OAK_FENCE.default_state);
        if r.is_corner(x, z) {
            sink.put(x, top + 3, z, Block::BLACK_BANNER.default_state);
            sink.put(x, top + 4, z, Block::RED_BANNER.default_state);
        } else if (x + z) % 2 == 0 {
            sink.put(x, top + 3, z, Block::DARK_OAK_SLAB.default_state);
        }
    } else {
        clear_above(sink, x, floor + 1, top, z);
        sink.put(x, floor, z, Block::COBBLED_DEEPSLATE.default_state);
        sink.put(x, floor + 5, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, floor + 10, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, floor + 15, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, floor + 20, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, top + 1, z, Block::DARK_OAK_PLANKS.default_state);
        if let Some((idx, dir)) = watchtower_stair_index(r, x, z) {
            for y in floor + 1..=top {
                if (y - floor - 1).rem_euclid(5) == idx {
                    sink.put(x, y, z, stair_state(&Block::DARK_OAK_STAIRS, dir));
                }
            }
        } else if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::LANTERN.default_state);
            sink.put(x, floor + 6, z, Block::LANTERN.default_state);
            sink.put(x, floor + 11, z, Block::LANTERN.default_state);
            sink.put(x, floor + 16, z, Block::LANTERN.default_state);
            sink.put(x, top, z, Block::LANTERN.default_state);
        }
        interior::furnish_watchtower(sink, r, x, floor, z, top, palette);
    }
}

fn place_ruined_keep(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let r = lot.rect;
    let keep_floor = clamped_ridge(plan, r, ground);
    foundation(sink, x, keep_floor, ground, z, palette);
    let wall_top = keep_floor + crate::scenes::RUINED_KEEP_H;
    let crypt_y = keep_floor - 5;
    let mix = (x.wrapping_mul(11) + z.wrapping_mul(17) + plan.seed as i32).unsigned_abs();
    let stone = ruin_mix_block(palette, mix);
    let edge = r.on_edge(x, z);
    if edge {
        for y in ground.min(crypt_y)..=wall_top {
            sink.put(x, y, z, stone);
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, keep_floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && mix % 4 == 0 {
            sink.put(x, keep_floor + 4, z, Block::IRON_BARS.default_state);
            sink.put(x, keep_floor + 9, z, Block::IRON_BARS.default_state);
            sink.put(x, keep_floor + 13, z, Block::IRON_BARS.default_state);
        }
        let sheared_corner = x <= r.min_x + 4 && z <= r.min_z + 4;
        if sheared_corner {
            sink.put(x, wall_top + 1, z, stone);
        } else if (x + z) % 2 == 0 {
            sink.put(x, wall_top + 1, z, stone);
            sink.put(x, wall_top + 2, z, palette.brick_wall);
        } else {
            sink.put(x, wall_top + 1, z, palette.slab);
        }
        if mix % 4 == 0 {
            sink.put(x, keep_floor + 2, z, Block::VINE.default_state);
        }
        if r.is_corner(x, z) && x == r.max_x && z == r.max_z {
            for y in wall_top + 1..=wall_top + 6 {
                sink.put(x, y, z, stone);
            }
            sink.put(x, wall_top + 7, z, palette.brick_wall);
        }
    } else {
        sink.put(x, keep_floor, z, palette.planks);
        clear_above(sink, x, keep_floor + 1, wall_top - 1, z);
        sink.put(x, keep_floor + 6, z, palette.planks);
        sink.put(x, keep_floor + 12, z, palette.planks);
        sink.put(x, keep_floor + 18, z, palette.planks);
        let (cx, cz) = r.center();
        if x == cx && z == cz {
            for y in crypt_y..keep_floor {
                sink.put(x, y, z, Block::LADDER.default_state);
            }
            sink.put(x, keep_floor + 1, z, Block::LADDER.default_state);
            sink.put(x, keep_floor + 7, z, Block::LADDER.default_state);
            sink.put(x, keep_floor + 13, z, Block::LADDER.default_state);
            sink.put(x, keep_floor + 19, z, Block::LADDER.default_state);
            sink.put(x, wall_top - 1, z, Block::LANTERN.default_state);
        } else {
            interior::furnish_hall(sink, r, x, keep_floor, z, wall_top, palette);
            if (x + z) % 4 == 0 {
                sink.put(x, keep_floor + 7, z, Block::BOOKSHELF.default_state);
            }
            if (x + z) % 5 == 0 {
                sink.put(x, keep_floor + 13, z, Block::CHEST.default_state);
            }
        }
        sink.put(x, wall_top, z, stone);
        sink.put(x, wall_top + 1, z, stone);
    }
    interior::furnish_crypt(sink, r, x, keep_floor, z, palette);
    if !edge {
        sink.put(x, wall_top, z, stone);
        sink.put(x, wall_top + 1, z, stone);
    }
    clear_hill_above_roof(sink, x, wall_top + 3, ground, z, false);
}

fn place_ruined_castle_mass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, ground, ground, z, palette);
    let mix = (x.wrapping_mul(13) + z.wrapping_mul(7) + plan.seed as i32).unsigned_abs();
    let stone = ruin_mix_block(palette, mix);
    let Some(scene) = plan
        .scene_at(x, z)
        .filter(|s| s.kind == crate::scenes::SceneKind::RuinedCastle)
    else {
        place_ruin(sink, plan, x, ground, z, palette);
        return;
    };
    let layout = crate::scenes::ruined_castle_layout(scene.rect);
    match layout.feature_at(x, z) {
        Some(crate::scenes::RuinFeature::Tower(tower)) => {
            place_ruin_tower_column(sink, plan, tower, x, ground, z, palette, mix, stone);
        }
        Some(crate::scenes::RuinFeature::Toppled) => {
            place_toppled_drum_column(sink, layout.toppled, x, ground, z, palette, stone);
        }
        Some(crate::scenes::RuinFeature::Chapel) => {
            place_ruined_gable_shell(sink, layout.chapel, x, ground, z, palette, mix, stone, 16);
        }
        Some(crate::scenes::RuinFeature::Hall) => {
            place_ruined_gable_shell(sink, layout.hall, x, ground, z, palette, mix, stone, 14);
        }
        Some(crate::scenes::RuinFeature::Gatehouse) => {
            place_ruined_gatehouse_column(
                sink,
                layout.gatehouse,
                x,
                ground,
                z,
                palette,
                mix,
                stone,
            );
        }
        Some(crate::scenes::RuinFeature::KeepShear) => {
            let edge = layout.shear.on_edge(x, z);
            let h = if edge {
                12 + (mix % 8) as i32
            } else {
                2 + (mix % 5) as i32
            };
            for y in ground..=ground + h {
                sink.put(x, y, z, stone);
            }
            if !edge && mix % 3 == 0 {
                sink.put(x, ground + h + 1, z, Block::COBWEB.default_state);
            } else if mix % 3 == 0 {
                sink.put(x, ground + h + 1, z, Block::VINE.default_state);
            }
            clear_above(sink, x, ground + h + 2, ground + 24, z);
        }
        Some(crate::scenes::RuinFeature::Shell(rect)) => {
            let h = if rect.on_edge(x, z) {
                2 + (mix % 4) as i32
            } else {
                1
            };
            for y in ground..=ground + h {
                sink.put(x, y, z, stone);
            }
            if mix % 4 == 0 {
                sink.put(x, ground + h + 1, z, Block::COBWEB.default_state);
            }
            clear_above(sink, x, ground + h + 2, ground + 16, z);
        }
        Some(crate::scenes::RuinFeature::Curtain { inner, breach }) => {
            let stretch = ((x / 18).wrapping_mul(5) + z / 18).unsigned_abs();
            let lowered = stretch % 6 == 0;
            let h = if breach {
                (mix % 3) as i32
            } else if lowered {
                5 + (mix % 3) as i32
            } else if inner {
                12
            } else {
                14
            };
            for y in ground..=ground + h {
                sink.put(x, y, z, stone);
            }
            if !breach && !lowered && !inner && (x + z) % 2 == 0 {
                sink.put(x, ground + h + 1, z, stone);
                sink.put(x, ground + h + 2, z, palette.brick_wall);
            } else if !breach && !lowered && inner {
                sink.put(x, ground + h + 1, z, palette.path);
            }
            if mix % 5 == 0 {
                sink.put(x, ground + (h / 2).max(1), z, Block::VINE.default_state);
            }
            clear_above(sink, x, ground + h + 3, ground + 24, z);
        }
        _ => {
            let h = 1 + (mix % 3) as i32;
            for y in ground..=ground + h {
                sink.put(x, y, z, stone);
            }
            clear_above(sink, x, ground + h + 2, ground + 14, z);
        }
    }
}

fn place_ruin_tower_column(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    tower: crate::scenes::RuinTowerPad,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    mix: u32,
    stone: &'static BlockState,
) {
    let shell = tower.on_shell(x, z);
    let floor = ridge_floor(plan, tower.rect());
    foundation(sink, x, floor, ground, z, palette);
    if tower.split && tower.shell_open(x, z) && shell {
        sink.put(x, ground, z, palette.grass);
        if mix % 3 == 0 {
            sink.put(x, ground + 1, z, stone);
            sink.put(x, ground + 2, z, stone);
        }
        clear_above(sink, x, ground + 3, ground + 18, z);
        return;
    }
    let h = if tower.roofed {
        16
    } else if tower.split {
        12
    } else {
        7 + (mix % 4) as i32
    };
    if shell {
        for y in ground.min(floor)..=floor + h {
            sink.put(x, y, z, stone);
        }
        if tower.roofed {
            let dist = isqrt(x - tower.cx, z - tower.cz);
            let cone = floor + h + 1 + (tower.radius - dist).max(0);
            for y in floor + h + 1..=cone {
                sink.put(x, y, z, palette.masonry((mix + y as u32) as u8));
            }
            if (x + z) % 2 == 0 {
                sink.put(x, cone + 1, z, palette.brick_wall);
            }
        } else if (x + z) % 2 == 0 {
            sink.put(x, floor + h + 1, z, stone);
            sink.put(x, floor + h + 2, z, palette.brick_wall);
        }
        if mix % 4 == 0 {
            sink.put(x, floor + 3, z, Block::VINE.default_state);
        }
        clear_above(sink, x, floor + h + 4, ground.max(floor) + 24, z);
    } else if tower.roofed {
        sink.put(x, floor, z, palette.planks);
        clear_above(sink, x, floor + 1, floor + h, z);
        sink.put(x, floor + 5, z, palette.planks);
        sink.put(x, floor + 10, z, palette.planks);
        sink.put(x, floor + h, z, palette.planks);
        if x == tower.cx && z == tower.cz {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 6, z, Block::LADDER.default_state);
            sink.put(x, floor + h - 1, z, Block::LANTERN.default_state);
        }
    } else {
        sink.put(x, ground, z, palette.grass);
        clear_above(sink, x, ground + 1, ground + 16, z);
    }
}

fn place_toppled_drum_column(
    sink: &mut impl BlockSink,
    drum: crate::scenes::ToppledDrum,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    stone: &'static BlockState,
) {
    let d2 = dist2_to_segment(x, z, drum.ax, drum.az, drum.bx, drum.bz);
    let r = drum.radius;
    let r2 = i64::from(r * r);
    let off = ((r2 - d2).max(0) as f64).sqrt() as i32;
    let top = ground + r + off;
    for y in ground..=top {
        sink.put(x, y, z, stone);
    }
    if (x + z) % 4 == 0 {
        sink.put(x, top + 1, z, palette.mossy);
    }
    clear_above(sink, x, top + 2, ground + 20, z);
}

fn place_ruined_gable_shell(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    mix: u32,
    stone: &'static BlockState,
    peak: i32,
) {
    if !rect.on_edge(x, z) {
        sink.put(x, ground, z, palette.cobble);
        clear_above(sink, x, ground + 1, ground + 12, z);
        if mix % 6 == 0 {
            sink.put(x, ground + 1, z, Block::COBWEB.default_state);
        } else if mix % 7 == 0 {
            sink.put(x, ground + 1, z, palette.slab);
        }
        return;
    }
    let along_x = rect.width() >= rect.depth();
    let gable = if along_x {
        x == rect.min_x || x == rect.max_x
    } else {
        z == rect.min_z || z == rect.max_z
    };
    let h = if gable {
        let span = if along_x { rect.depth() } else { rect.width() };
        let mid = if along_x {
            (z - rect.min_z).abs().min((rect.max_z - z).abs())
        } else {
            (x - rect.min_x).abs().min((rect.max_x - x).abs())
        };
        (peak - (span / 2 - mid).abs()).max(6)
    } else {
        6 + (mix % 3) as i32
    };
    for y in ground..=ground + h {
        sink.put(x, y, z, stone);
    }
    if !rect.is_corner(x, z) && mix % 5 == 0 && h >= 5 {
        sink.put(x, ground + 3, z, Block::AIR.default_state);
        sink.put(x, ground + 4, z, Block::AIR.default_state);
    }
    if mix % 4 == 0 {
        sink.put(x, ground + h + 1, z, Block::VINE.default_state);
    }
    clear_above(sink, x, ground + h + 2, ground + 18, z);
}

fn place_ruined_gatehouse_column(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    mix: u32,
    stone: &'static BlockState,
) {
    let (cx, _cz) = rect.center();
    let passage = (x - cx).abs() <= 2;
    if passage {
        sink.put(x, ground, z, palette.path);
        clear_above(sink, x, ground + 1, ground + 10, z);
        sink.put(x, ground + 1, z, Block::IRON_BARS.default_state);
        if mix % 2 == 0 {
            sink.put(x, ground + 2, z, Block::IRON_BARS.default_state);
        }
        return;
    }
    let turret = x <= rect.min_x + 5 || x >= rect.max_x - 5;
    let h = if turret { 11 } else { 7 };
    for y in ground..=ground + h {
        sink.put(x, y, z, stone);
    }
    if turret && (x + z) % 2 == 0 {
        sink.put(x, ground + h + 1, z, stone);
        sink.put(x, ground + h + 2, z, palette.brick_wall);
    }
    clear_above(sink, x, ground + h + 3, ground + 20, z);
}

fn place_ruined_castle_yard(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let mix = scatter_mix(x, z, plan.seed);
    let layout = plan.scene_at(x, z).and_then(|scene| {
        (scene.kind == crate::scenes::SceneKind::RuinedCastle)
            .then(|| crate::scenes::ruined_castle_layout(scene.rect))
    });
    let in_nave = layout.is_some_and(|l| l.chapel.contains(x, z) || l.hall.contains(x, z));
    let near = layout.is_some_and(|l| l.near_wall(x, z));
    sink.put(
        x,
        ground,
        z,
        if in_nave {
            palette.cobble
        } else if near {
            match mix % 9 {
                0 => palette.mossy,
                1 => Block::COARSE_DIRT.default_state,
                2 => palette.mossy_bricks,
                _ => palette.grass,
            }
        } else {
            match mix % 36 {
                0 => palette.mossy,
                _ => palette.grass,
            }
        },
    );
    clear_above(sink, x, ground + 1, ground + 14, z);
    if in_nave {
        if mix % 8 == 0 {
            sink.put(x, ground + 1, z, Block::COBWEB.default_state);
        } else if mix % 11 == 0 {
            sink.put(x, ground + 1, z, palette.slab);
        }
        return;
    }
    if near {
        match mix % 9 {
            0 => sink.put(x, ground + 1, z, Block::VINE.default_state),
            1 => sink.put(x, ground + 1, z, Block::COBWEB.default_state),
            2 => sink.put(x, ground + 1, z, Block::OAK_SAPLING.default_state),
            3 => sink.put(x, ground + 1, z, Block::FERN.default_state),
            4 => {
                sink.put(x, ground + 1, z, palette.cobble);
                sink.put(x, ground + 2, z, palette.mossy);
            }
            _ => {}
        }
    } else {
        match mix % 48 {
            0 => sink.put(x, ground + 1, z, Block::FERN.default_state),
            1 => sink.put(x, ground + 1, z, Block::OAK_SAPLING.default_state),
            _ => {}
        }
    }
}

fn place_castle_ruin_yard(
    sink: &mut impl BlockSink,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let mix = (x.wrapping_mul(19) + z.wrapping_mul(13)).unsigned_abs();
    sink.put(
        x,
        ground,
        z,
        match mix % 6 {
            0 => palette.cobble,
            1 => palette.mossy,
            2 => Block::COARSE_DIRT.default_state,
            _ => palette.grass,
        },
    );
    clear_above(sink, x, ground + 1, ground + 10, z);
    if mix % 9 == 0 {
        sink.put(x, ground + 1, z, palette.cobble);
        sink.put(x, ground + 2, z, palette.andesite);
    } else if mix % 7 == 0 {
        sink.put(x, ground + 1, z, Block::VINE.default_state);
    }
}

fn place_bandit_lookout(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::WatchPost);
    let mut base = ground;
    for zz in rect.min_z..=rect.max_z {
        for xx in rect.min_x..=rect.max_x {
            base = base.max(plan.heights.height(xx, zz) - 1);
        }
    }
    let war = plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp);
    let loft = base + if war { 7 } else { 5 };
    let post = rect.is_corner(x, z);
    sink.put(x, ground, z, palette.path);
    if post {
        for y in ground + 1..=loft {
            sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
        }
        sink.put(x, loft + 1, z, Block::DARK_OAK_FENCE.default_state);
        if x == rect.min_x {
            sink.put(x, loft + 2, z, Block::BLACK_BANNER.default_state);
        } else {
            sink.put(x, loft + 2, z, Block::LANTERN.default_state);
        }
        return;
    }
    for y in ground + 1..loft {
        sink.put(x, y, z, Block::AIR.default_state);
    }
    sink.put(x, loft, z, Block::DARK_OAK_PLANKS.default_state);
    sink.put(x, loft + 1, z, Block::DARK_OAK_FENCE.default_state);
    if x == rect.min_x {
        for y in ground + 1..=loft {
            sink.put(x, y, z, Block::LADDER.default_state);
        }
    }
}

fn place_burnt(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, ground, ground, z, palette);
    let mix = (x.wrapping_mul(19) + z.wrapping_mul(11) + plan.seed as i32).unsigned_abs();
    let edge = Dir::ALL
        .iter()
        .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::Burnt);
    sink.put(x, ground, z, Block::COAL_BLOCK.default_state);
    if edge && mix % 4 != 0 {
        let h = 1 + (mix % 3) as i32;
        for y in ground + 1..=ground + h {
            sink.put(
                x,
                y,
                z,
                if mix % 2 == 0 {
                    Block::DARK_OAK_PLANKS.default_state
                } else {
                    palette.cobble
                },
            );
        }
        if mix % 5 == 0 {
            sink.put(x, ground + h + 1, z, Block::CAMPFIRE.default_state);
        }
    } else if mix % 7 == 0 {
        sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
    } else if mix % 5 == 0 {
        sink.put(x, ground + 1, z, Block::COBBLESTONE.default_state);
    }
    clear_above(sink, x, ground + 4, ground + 12, z);
}

fn place_mine_head(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::MineHead);
    let (cx, cz) = rect.center();
    let top = ground + 12;
    foundation(sink, x, ground, ground, z, palette);
    if rect.is_corner(x, z) {
        for y in ground + 1..=top {
            sink.put(x, y, z, Block::OAK_LOG.default_state);
        }
        sink.put(x, top + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, top + 2, z, Block::LANTERN.default_state);
        return;
    }
    if rect.on_edge(x, z) {
        sink.put(x, ground, z, palette.path);
        clear_above(sink, x, ground + 1, top - 1, z);
        if x == cx || z == cz {
            for y in top - 1..=top {
                sink.put(x, y, z, Block::OAK_LOG.default_state);
            }
            sink.put(x, top + 1, z, Block::OAK_FENCE.default_state);
        }
        return;
    }
    for y in (ground - 2).max(sink.floor_min() + 1)..ground {
        sink.put(x, y, z, palette.cobble);
    }
    clear_above(sink, x, ground, top - 1, z);
    if x == cx || z == cz {
        sink.put(x, top, z, Block::OAK_LOG.default_state);
    }
    if x == cx && z == cz {
        sink.put(x, ground - 1, z, Block::AIR.default_state);
        sink.put(x, ground, z, Block::AIR.default_state);
        for y in (ground - 1)..top {
            sink.put(x, y, z, Block::LADDER.default_state);
        }
        sink.put(x, top + 1, z, Block::OAK_LOG.default_state);
        sink.put(x, top + 2, z, Block::OAK_FENCE.default_state);
        sink.put(x, top + 3, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, top + 4, z, Block::LANTERN.default_state);
        return;
    }
    let manh = (x - cx).abs() + (z - cz).abs();
    if manh == 1 {
        sink.put(x, top + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, top + 2, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, top + 3, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, top + 4, z, Block::OAK_FENCE.default_state);
    }
    if manh == 2 {
        sink.put(x, top + 2, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, top + 3, z, Block::OAK_FENCE.default_state);
    }
}

fn place_mine_adit(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::MineAdit);
    let (cx, cz) = rect.center();
    foundation(sink, x, ground, ground, z, palette);
    clear_above(sink, x, ground + 1, ground + 6, z);
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + 4 {
            sink.put(x, y, z, Block::OAK_LOG.default_state);
        }
        sink.put(x, ground + 5, z, Block::OAK_LOG.default_state);
        return;
    }
    if rect.on_edge(x, z) {
        sink.put(x, ground, z, Block::OAK_PLANKS.default_state);
        sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 4, z, Block::OAK_LOG.default_state);
        sink.put(x, ground + 5, z, Block::OAK_SLAB.default_state);
        if x == cx || z == cz {
            interior::place_door(sink, x, ground + 1, z, interior::outward(rect, x, z), false);
        }
        return;
    }
    sink.put(x, ground, z, palette.cobble);
    sink.put(x, ground + 1, z, Block::RAIL.default_state);
    clear_above(sink, x, ground + 2, ground + 4, z);
    if x == cx && z == cz {
        sink.put(x, ground + 1, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, ground + 2, z, Block::CHEST.default_state);
    }
}

fn place_mine_rail(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground, z, palette.cobble);
    sink.put(x, ground + 1, z, Block::RAIL.default_state);
    clear_above(sink, x, ground + 2, ground + 5, z);
    if (x + z).rem_euclid(4) == 0 {
        sink.put(x, ground + 1, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, ground + 2, z, Block::OAK_SLAB.default_state);
        sink.put(x, ground + 3, z, Block::CHEST.default_state);
    }
}

fn place_mine_spoil(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::SiegeCamp)
    {
        sink.put(x, ground, z, Block::COARSE_DIRT.default_state);
        sink.put(x, ground + 1, z, Block::DIRT.default_state);
        sink.put(x, ground + 2, z, palette.grass);
        if (x + z) % 4 == 0 {
            sink.put(x, ground + 2, z, palette.cobble);
        }
        clear_above(sink, x, ground + 3, ground + 6, z);
        return;
    }
    let rect = blob_of(plan, x, z, CellKind::MineSpoil);
    let (cx, cz) = rect.center();
    let dist = (x - cx).abs().max((z - cz).abs());
    let mix = (x.wrapping_mul(9) + z.wrapping_mul(5) + plan.seed as i32).unsigned_abs();
    let quarry = plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::Quarry);
    let h = if quarry {
        (4 - dist).clamp(1, 5) + (mix % 2) as i32
    } else {
        1 + (mix % 3) as i32
    };
    for y in ground..=ground + h {
        sink.put(
            x,
            y,
            z,
            if mix % 3 == 0 {
                Block::GRAVEL.default_state
            } else if mix % 3 == 1 {
                palette.cobble
            } else if quarry && y == ground + h {
                Block::COARSE_DIRT.default_state
            } else {
                Block::TUFF.default_state
            },
        );
    }
    clear_above(sink, x, ground + h + 1, ground + h + 3, z);
}

fn place_hermit_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = plan
        .scenes
        .iter()
        .find(|scene| {
            scene.kind == crate::scenes::SceneKind::HermitTower && scene.rect.contains(x, z)
        })
        .map_or_else(
            || blob_of(plan, x, z, CellKind::WatchPost),
            |scene| scene.rect,
        );
    let (cx, cz) = rect.center();
    let dx = x - cx;
    let dz = z - cz;
    let dist2 = dx * dx + dz * dz;
    let grade = plan.heights.height(x, z) - 1;
    let top = grade + 16;
    foundation(sink, x, floor, ground, z, palette);
    if dist2 > 5 {
        sink.put(x, floor, z, palette.cobble);
        if dist2 <= 8 {
            sink.put(x, floor + 1, z, palette.brick_wall);
            if dz >= 1 {
                sink.put(x, floor + 1, z, Block::OAK_FENCE.default_state);
            }
        }
        return;
    }
    let wall = dist2 >= 4;
    let mix = (x.wrapping_mul(7) + z.wrapping_mul(11)).unsigned_abs();
    if wall {
        let stone = if mix % 3 == 0 {
            palette.mossy
        } else {
            palette.cobble
        };
        for y in ground.min(floor)..=top {
            sink.put(x, y, z, stone);
        }
        let door = dx == 0 && dz == 2;
        if door {
            interior::place_door(sink, x, floor + 1, z, Dir::South, true);
            sink.put(x, floor + 3, z, stone);
        } else if (x + z) % 2 == 0 {
            sink.put(x, floor + 8, z, Block::GLASS_PANE.default_state);
            sink.put(x, floor + 12, z, Block::GLASS_PANE.default_state);
        }
        if dx == 1 && dz == 2 {
            for y in top + 1..=top + 4 {
                sink.put(x, y, z, palette.bricks);
            }
            sink.put(x, top + 5, z, Block::CAMPFIRE.default_state);
        } else {
            sink.put(x, top + 1, z, palette.brick_wall);
            sink.put(x, top + 2, z, Block::SPRUCE_SLAB.default_state);
        }
        if dz == 2 && dx == -1 {
            sink.put(x, top + 1, z, Block::SPRUCE_PLANKS.default_state);
            sink.put(x, top + 2, z, Block::SPRUCE_FENCE.default_state);
            sink.put(x, top + 3, z, Block::LANTERN.default_state);
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, palette.planks);
        sink.put(x, floor + 6, z, palette.planks);
        sink.put(x, floor + 11, z, palette.planks);
        sink.put(x, top, z, palette.planks);
        if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 7, z, Block::LADDER.default_state);
            sink.put(x, floor + 12, z, Block::LADDER.default_state);
            sink.put(x, top + 1, z, Block::LANTERN.default_state);
        } else if dx == 1 && dz == 0 {
            sink.put(x, floor + 2, z, Block::RED_BED.default_state);
        } else if dx == -1 && dz == 0 {
            sink.put(x, floor + 8, z, Block::BOOKSHELF.default_state);
            sink.put(x, floor + 9, z, Block::BOOKSHELF.default_state);
        } else if dx == 0 && dz == -1 {
            sink.put(x, floor + 12, z, Block::CRAFTING_TABLE.default_state);
        }
    }
}

fn place_standing_stone(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let fallen = matches!(plan.occ.kind(x + 1, z), CellKind::StandingStone)
        || matches!(plan.occ.kind(x - 1, z), CellKind::StandingStone);
    if fallen {
        sink.put(x, ground, z, palette.cobble);
        sink.put(x, ground + 1, z, palette.andesite);
        sink.put(x, ground + 2, z, Block::STONE_SLAB.default_state);
        clear_above(sink, x, ground + 3, ground + 8, z);
        return;
    }
    let inner = (-2i32..=2).any(|dx| {
        (-2i32..=2).any(|dz| {
            dx.abs() + dz.abs() <= 2 && matches!(plan.occ.kind(x + dx, z + dz), CellKind::Fountain)
        })
    });
    let mix = (x.wrapping_mul(5) + z.wrapping_mul(9) + plan.seed as i32).unsigned_abs();
    let h = if inner {
        3 + (mix % 2) as i32
    } else {
        4 + (mix % 4) as i32
    };
    for y in ground..=ground + h {
        sink.put(
            x,
            y,
            z,
            if y == ground {
                palette.mossy
            } else if (x + z + y) % 2 == 0 {
                palette.andesite
            } else {
                Block::STONE.default_state
            },
        );
    }
    if mix % 3 == 0 {
        sink.put(x, ground + h + 1, z, Block::VINE.default_state);
    }
}

fn place_gallows(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp) {
        let rect = blob_of(plan, x, z, CellKind::Gallows);
        sink.put(x, ground, z, palette.path);
        clear_above(sink, x, ground + 1, ground + 5, z);
        let along_x = rect.width() >= rect.depth();
        let end = if along_x {
            x == rect.min_x || x == rect.max_x
        } else {
            z == rect.min_z || z == rect.max_z
        };
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::DARK_OAK_FENCE.default_state);
        if end {
            sink.put(x, ground + 3, z, Block::DARK_OAK_FENCE.default_state);
        } else {
            sink.put(
                x,
                ground + 3,
                z,
                if (x + z) % 2 == 0 {
                    Block::BROWN_WOOL.default_state
                } else {
                    Block::WHITE_WOOL.default_state
                },
            );
        }
        return;
    }
    for y in ground..=ground + 4 {
        sink.put(x, y, z, palette.log);
    }
    sink.put(x, ground + 5, z, palette.log);
    sink.put(x + 1, ground + 5, z, palette.log);
    sink.put(x + 1, ground + 4, z, Block::IRON_CHAIN.default_state);
    sink.put(x + 1, ground + 3, z, Block::OAK_FENCE.default_state);
    sink.put(x, ground + 1, z, palette.cobble);
}

fn place_watch_post(
    sink: &mut impl BlockSink,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    for y in floor..=floor + 8 {
        sink.put(x, y, z, palette.cobble);
    }
    sink.put(x, floor + 9, z, palette.brick_wall);
    sink.put(x, floor + 10, z, Block::LANTERN.default_state);
}

fn place_forge_yard(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 4, z);
    match (x + z * 3).unsigned_abs() % 11 {
        0 => sink.put(x, ground + 1, z, Block::ANVIL.default_state),
        1 => sink.put(x, ground + 1, z, Block::BLAST_FURNACE.default_state),
        2 => {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(x, ground + 2, z, Block::LANTERN.default_state);
        }
        3 => sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state),
        _ => {}
    }
}

fn place_farm(sink: &mut impl BlockSink, plan: &TownPlan, x: i32, ground: i32, z: i32, edge: bool) {
    if edge {
        sink.put(x, ground, z, palette_dirt());
        let pasture = Dir::ALL
            .iter()
            .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) == CellKind::Pasture);
        if pasture {
            sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
            return;
        }
        let hedge = (x + z) % 3 != 0;
        if hedge {
            sink.put(x, ground + 1, z, Block::OAK_LEAVES.default_state);
            if (x + z) % 5 == 0 {
                sink.put(x, ground + 2, z, Block::OAK_LEAVES.default_state);
            }
        } else {
            sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
        }
        return;
    }
    if (x + z * 3) % 9 == 0 {
        sink.put(x, ground, z, Block::WATER.default_state);
        return;
    }
    if (x % 11 == 0) && (z % 11 == 0) {
        place_scarecrow(sink, x, ground, z);
        return;
    }
    sink.put(x, ground, z, Block::FARMLAND.default_state);
    let mix = ((plan.seed as i32) ^ x.wrapping_mul(13) ^ z.wrapping_mul(29)).unsigned_abs();
    let age = (mix % 8) as u8;
    let crop = match mix % 4 {
        0 => &Block::CARROTS,
        1 => &Block::POTATOES,
        _ => &Block::WHEAT,
    };
    let props = WheatLikeProperties { r#age: age.min(7) };
    sink.put(
        x,
        ground + 1,
        z,
        BlockState::from_id(props.to_state_id(crop)),
    );
    if mix % 23 == 0 {
        sink.put(x, ground + 1, z, Block::HAY_BLOCK.default_state);
    }
}

fn palette_dirt() -> &'static BlockState {
    Block::DIRT.default_state
}

fn place_scarecrow(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32) {
    sink.put(x, ground, z, Block::FARMLAND.default_state);
    sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
    sink.put(x, ground + 2, z, Block::HAY_BLOCK.default_state);
    sink.put(x, ground + 3, z, Block::CARVED_PUMPKIN.default_state);
}

fn place_well(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let blob = blob_of(plan, x, z, CellKind::Well);
    let (wx, wz) = blob.center();
    let dx = x - wx;
    let dz = z - wz;
    let y = city_surface_y(sink, plan, x, ground, z, palette);
    sink.put(x, y, z, palette.cobble);
    if dx == 0 && dz == 0 {
        sink.put(x, y, z, MARKER_FLOOR.default_state);
        sink.put(x, y + 1, z, Block::WATER.default_state);
    } else if dx.abs() <= 1 && dz.abs() <= 1 {
        sink.put(x, y + 1, z, palette.cobble);
        sink.put(x, y + 2, z, palette.cobble);
    }
    if dx.abs() == 2 && dz.abs() == 2 {
        sink.put(x, y + 1, z, palette.log);
        sink.put(x, y + 2, z, palette.log);
        sink.put(x, y + 3, z, palette.log);
        sink.put(x, y + 4, z, palette.slab);
    }
}

fn place_cracked_well(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let blob = blob_of(plan, x, z, CellKind::Well);
    let (wx, wz) = blob.center();
    let dx = x - wx;
    let dz = z - wz;
    sink.put(
        x,
        ground,
        z,
        if (x + z) % 3 == 0 {
            palette.mossy
        } else {
            palette.cobble
        },
    );
    if dx == 0 && dz == 0 {
        sink.put(x, ground, z, MARKER_FLOOR.default_state);
        sink.put(x, ground + 1, z, Block::WATER.default_state);
        return;
    }
    if dx.abs() <= 1 && dz.abs() <= 1 {
        sink.put(x, ground + 1, z, palette.mossy);
        if dx + dz != 1 {
            sink.put(x, ground + 2, z, palette.cobble);
        }
    }
    if dx.abs() == 2 && dz.abs() == 2 && !(dx == 2 && dz == 2) {
        sink.put(x, ground + 1, z, palette.log);
        sink.put(x, ground + 2, z, palette.slab);
    }
}

fn place_stronghold_forge(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let eaves = floor + 6;
    let (roof_y, _) = gable_roof_y_pitch(r, x, z, eaves, 0, 1);
    let (cx, cz) = r.center();
    sink.put(x, floor, z, Block::COBBLED_DEEPSLATE.default_state);
    if r.on_edge(x, z) {
        for y in floor + 1..roof_y {
            sink.put(
                x,
                y,
                z,
                if r.is_corner(x, z) {
                    Block::DARK_OAK_LOG.default_state
                } else {
                    Block::DEEPSLATE_BRICKS.default_state
                },
            );
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && (x + z) % 2 == 0 {
            sink.put(x, floor + 2, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 3, z, Block::IRON_BARS.default_state);
        }
        if x == r.max_x && z == r.min_z {
            for y in roof_y..=roof_y + 4 {
                sink.put(x, y, z, Block::COBBLED_DEEPSLATE.default_state);
            }
            sink.put(x, roof_y + 5, z, Block::CAMPFIRE.default_state);
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 1, z);
        if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::MAGMA_BLOCK.default_state);
            sink.put(x, floor + 2, z, Block::CAMPFIRE.default_state);
        } else if x == cx + 1 && z == cz {
            sink.put(x, floor + 1, z, Block::ANVIL.default_state);
        } else if x == cx - 1 && z == cz {
            sink.put(x, floor + 1, z, Block::BLAST_FURNACE.default_state);
        } else if (x + z) % 4 == 0 {
            sink.put(x, floor + 1, z, Block::CHEST.default_state);
        }
        sink.put(x, roof_y - 1, z, Block::LANTERN.default_state);
    }
    write_pitched_roof(
        sink,
        r,
        x,
        eaves,
        z,
        palette,
        0,
        1,
        &Block::DARK_OAK_STAIRS,
        Block::DARK_OAK_SLAB.default_state,
        Block::DARK_OAK_PLANKS.default_state,
    );
}

fn place_stronghold_watch_post(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::WatchPost);
    let top = ground + 8;
    let _ = palette;
    sink.put(x, ground, z, Block::COBBLED_DEEPSLATE.default_state);
    if rect.on_edge(x, z) {
        for y in ground + 1..=top {
            sink.put(
                x,
                y,
                z,
                if rect.is_corner(x, z) || y <= ground + 2 {
                    Block::DARK_OAK_LOG.default_state
                } else {
                    Block::DEEPSLATE_BRICKS.default_state
                },
            );
        }
        sink.put(x, top + 1, z, Block::DARK_OAK_FENCE.default_state);
        if rect.is_corner(x, z) {
            sink.put(x, top + 2, z, Block::BLACK_BANNER.default_state);
        }
        return;
    }
    clear_above(sink, x, ground + 1, top, z);
    sink.put(x, top, z, Block::DARK_OAK_PLANKS.default_state);
    sink.put(x, top + 1, z, Block::DARK_OAK_FENCE.default_state);
    if x == rect.min_x + 1 && z == rect.min_z + 1 {
        for y in ground + 1..=top {
            sink.put(x, y, z, Block::LADDER.default_state);
        }
    }
}

fn place_curtain(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    height: i32,
    castle: bool,
) {
    foundation(sink, x, floor, ground, z, palette);
    terrace_edge(sink, plan, x, floor, z, palette);
    let top = floor + height;
    for y in floor..=top {
        let v = ((x.wrapping_mul(3) + z + y) as u8) & 15;
        sink.put(
            x,
            y,
            z,
            if castle {
                palette.masonry(v)
            } else if height >= 8 {
                palette.city_masonry(v)
            } else {
                palette.foundation(v % 5 == 0)
            },
        );
    }
    if castle {
        // Darker plinth: cobble / andesite / tuff, mossy near grade.
        for y in floor..=floor + 2 {
            let mix = ((x.wrapping_mul(5) + z.wrapping_mul(11) + y) as u8) % 5;
            let block = match mix {
                0 | 1 => palette.cobble,
                2 => palette.andesite,
                3 => Block::TUFF.default_state,
                _ => palette.mossy,
            };
            sink.put(x, y, z, block);
        }
        if top >= floor + 4 {
            sink.put(x, floor + 4, z, palette.andesite);
        }
        if top >= floor + 8 {
            sink.put(x, floor + 8, z, palette.andesite);
        }
        if (x + z) % 4 == 0 {
            sink.put(x, floor + 5, z, Block::IRON_BARS.default_state);
        }
        if outer_wall_face(plan, x, z) && (x.wrapping_mul(7) + z) % 11 == 0 {
            sink.put(x, floor + 3, z, Block::VINE.default_state);
        }
    }
    let outer = wall_is_outer(plan, x, z);
    if outer {
        if ((x + z) & 1) == 0 {
            let cap = if castle {
                palette.masonry(1)
            } else {
                palette.city_masonry(1)
            };
            sink.put(x, top + 1, z, cap);
            if height >= 8 {
                sink.put(
                    x,
                    top + 2,
                    z,
                    if castle {
                        palette.masonry(2)
                    } else {
                        palette.city_masonry(2)
                    },
                );
            } else {
                sink.put(x, top + 2, z, palette.brick_wall);
            }
        } else if castle {
            // Same-column corbel: an outward stair standing in for a machicolation.
            if let Some(face) = outer_facing(plan, x, z) {
                sink.put(x, top, z, stair_state(palette.brick_stairs, face));
            }
            sink.put(x, top + 1, z, palette.fence);
            sink.put(x, top + 2, z, palette.slab);
        } else if height >= 8 {
            sink.put(x, top + 1, z, palette.slab);
        }
        if castle && r_banner(x, z) {
            sink.put(
                x,
                top + 3,
                z,
                if (x + z) % 3 == 0 {
                    Block::BLACK_BANNER.default_state
                } else {
                    Block::RED_BANNER.default_state
                },
            );
        }
        if castle && (x + z) % 9 == 0 {
            sink.put(x, top - 1, z, Block::LANTERN.default_state);
        }
    } else {
        sink.put(x, top + 1, z, palette.path);
        if (x + z) % 4 == 0 {
            sink.put(x, top + 2, z, Block::LANTERN.default_state);
        }
    }
}

fn r_banner(x: i32, z: i32) -> bool {
    (x + z * 3) % 13 == 0
}

fn outer_wall_face(plan: &TownPlan, x: i32, z: i32) -> bool {
    wall_is_outer(plan, x, z)
}

fn wall_is_outer(plan: &TownPlan, x: i32, z: i32) -> bool {
    Dir::ALL.iter().any(|dir| {
        matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::Empty
                | CellKind::Harbor
                | CellKind::Dock
                | CellKind::CastleMoat
                | CellKind::Farm
                | CellKind::FarmEdge
                | CellKind::Orchard
                | CellKind::Pasture
                | CellKind::CityDitch
                | CellKind::Grave
                | CellKind::Ruin
                | CellKind::Palisade
                | CellKind::Tent
                | CellKind::WarTent
                | CellKind::CampCourt
                | CellKind::Arcade
                | CellKind::Lychgate
                | CellKind::FortressCourt
                | CellKind::WindSail
                | CellKind::MineHead
                | CellKind::MineRail
                | CellKind::MineSpoil
                | CellKind::Ship
                | CellKind::TourneyList
                | CellKind::TourneyStand
                | CellKind::Burnt
        )
    })
}

fn outer_facing(plan: &TownPlan, x: i32, z: i32) -> Option<Dir> {
    Dir::ALL.iter().copied().find(|dir| {
        matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::Empty
                | CellKind::Harbor
                | CellKind::Dock
                | CellKind::CastleMoat
                | CellKind::Farm
                | CellKind::FarmEdge
                | CellKind::Orchard
                | CellKind::Pasture
                | CellKind::CityDitch
        )
    })
}

fn place_round_city_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let top = floor + 22;
    for y in floor..=top {
        sink.put(
            x,
            y,
            z,
            palette.city_masonry(((x.wrapping_mul(5) + y) as u8) & 15),
        );
    }
    let rim = Dir::ALL
        .iter()
        .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::TownTower);
    if rim {
        if ((x + z) & 1) == 0 {
            sink.put(x, top + 1, z, palette.city_masonry(2));
            sink.put(x, top + 2, z, palette.brick_wall);
        }
        if (x + z) % 3 == 0 {
            sink.put(x, floor + 8, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 14, z, Block::IRON_BARS.default_state);
        }
        if (x + z) % 11 == 0 {
            sink.put(x, top + 3, z, Block::RED_BANNER.default_state);
        }
    } else {
        sink.put(x, top + 1, z, palette.path);
        let (cx, cz) = blob_of(plan, x, z, CellKind::TownTower).center();
        if x == cx && z == cz {
            sink.put(x, top + 2, z, Block::LANTERN.default_state);
        }
    }
}

fn place_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    half: i32,
    height: i32,
) {
    foundation(sink, x, floor, ground, z, palette);
    let top = floor + height;
    for y in floor..=top {
        sink.put(
            x,
            y,
            z,
            palette.masonry(((x.wrapping_mul(5) + y) as u8) & 15),
        );
    }
    let lx = (x & 7) - 3;
    let lz = (z & 7) - 3;
    let ring = lx.abs().max(lz.abs());
    if ring <= half / 2 {
        sink.put(x, top + 1, z, palette.bricks);
        if ring <= 1 {
            sink.put(x, top + 2, z, stair_state(palette.brick_stairs, Dir::South));
        }
        if ring == 0 {
            sink.put(x, top + 3, z, Block::LANTERN.default_state);
        }
    }
    if ((x + z) & 1) == 0 {
        sink.put(x, top + 1, z, palette.masonry(2));
        sink.put(x, top + 2, z, palette.brick_wall);
    }
    if (x + z) % 3 == 0 {
        sink.put(x, floor + 5, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 10, z, Block::IRON_BARS.default_state);
    }
    if (x + z) % 11 == 0 {
        sink.put(x, top + 3, z, Block::RED_BANNER.default_state);
    }
    let _ = plan;
}

fn place_shaped_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    spec: TowerSpec,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let floor = ridge_floor(plan, spec.bounds());
    foundation(sink, x, floor, ground, z, palette);
    let top = floor + spec.height;
    let rim = on_shell(spec, x, z);
    let (roof_y, _) = if palette.kind.is_desert() {
        (top + 2, Dir::North)
    } else {
        mass_roof_y(spec, x, z, top)
    };
    let cellar = spec.inner && spec.height >= 16 && floor >= plan.heights.sea_level + 8;
    if cellar && rim {
        for y in floor - 6..floor {
            sink.put(
                x,
                y,
                z,
                palette.masonry(((x.wrapping_mul(5) + y) as u8) & 15),
            );
        }
    }
    if rim {
        let wall_top = if palette.kind.is_desert() {
            top + 1
        } else {
            roof_y.saturating_sub(1).max(top)
        };
        for y in floor..=wall_top {
            let block = if y <= floor + 2 {
                match ((x + y) as u8) % 4 {
                    0 => palette.andesite,
                    1 => Block::TUFF.default_state,
                    _ => palette.cobble,
                }
            } else if y == floor + 4 || y == floor + 8 {
                palette.andesite
            } else {
                palette.masonry(((x.wrapping_mul(5) + y) as u8) & 15)
            };
            sink.put(x, y, z, block);
        }
        if (x + z) % 3 == 0 {
            sink.put(
                x,
                floor + spec.height / 3,
                z,
                Block::IRON_BARS.default_state,
            );
            sink.put(
                x,
                floor + spec.height * 2 / 3,
                z,
                Block::IRON_BARS.default_state,
            );
        }
        if spec.inner && spec.radius >= 3 && (x + z) % 5 == 0 {
            sink.put(x, floor + 6, z, Block::GLASS_PANE.default_state);
        }
        if keep_door_at(plan, spec, x, z) {
            interior::place_door(sink, x, floor + 1, z, keep_door_facing(plan, spec), true);
        }
        interior::rim_sconce(sink, x, floor + 3, z);
    } else {
        if cellar {
            sink.put(x, floor - 6, z, palette.cobble);
            clear_above(sink, x, floor - 5, floor - 1, z);
        }
        clear_above(sink, x, floor + 1, top - 1, z);
        for s in 0..=spec.height / 4 {
            let y = floor + s * 4;
            if y < top {
                sink.put(x, y, z, palette.planks);
            }
        }
        sink.put(x, top, z, palette.planks);
        if matches!(spec.roof, RoofKind::Crenellated) {
            sink.put(x, top, z, palette.path);
        }
        interior::furnish_keep_mass(sink, spec, x, floor, z, top, palette, cellar);
    }
    place_mass_roof(sink, spec, x, z, top, palette);
    if rim && matches!(spec.roof, RoofKind::Crenellated) && ((x + z) & 1) == 0 {
        sink.put(x, top + 1, z, palette.masonry(2));
        sink.put(x, top + 2, z, palette.brick_wall);
    }
    if rim && spec.radius >= 4 && (x - spec.cx).abs() + (z - spec.cz).abs() == spec.radius {
        sink.put(x, top + 3, z, Block::RED_BANNER.default_state);
    }
}

fn on_shell(spec: TowerSpec, x: i32, z: i32) -> bool {
    spec.contains(x, z)
        && Dir::ALL
            .iter()
            .any(|dir| !spec.contains(x + dir.dx(), z + dir.dz()))
}

fn keep_door_at(plan: &TownPlan, spec: TowerSpec, x: i32, z: i32) -> bool {
    if !on_shell(spec, x, z) {
        return false;
    }
    let (hx, hz) = plan.castle.hall.center();
    let tx = (hx - spec.cx).signum();
    let tz = (hz - spec.cz).signum();
    if tz.abs() >= tx.abs() {
        x == spec.cx && z == spec.cz + tz * spec.radius
    } else {
        z == spec.cz && x == spec.cx + tx * spec.radius
    }
}

fn keep_door_facing(plan: &TownPlan, spec: TowerSpec) -> Dir {
    let (hx, hz) = plan.castle.hall.center();
    let dx = hx - spec.cx;
    let dz = hz - spec.cz;
    if dz.abs() >= dx.abs() {
        if dz >= 0 { Dir::South } else { Dir::North }
    } else if dx >= 0 {
        Dir::East
    } else {
        Dir::West
    }
}

fn mass_roof_y(spec: TowerSpec, x: i32, z: i32, top: i32) -> (i32, Dir) {
    let dx = x - spec.cx;
    let dz = z - spec.cz;
    let dist = isqrt(dx, dz);
    // Chebyshev keeps the four square-pyramid faces the same height.
    // Euclidean dist made diagonal eaves sit lower than cardinal ones, so a
    // SE view showed two tall far faces behind a stepped near half (a V).
    let cheb = dx.abs().max(dz.abs());
    let out = if dx.abs() >= dz.abs() {
        if dx < 0 { Dir::West } else { Dir::East }
    } else if dz < 0 {
        Dir::North
    } else {
        Dir::South
    };
    match spec.roof {
        RoofKind::Crenellated => (top, out),
        RoofKind::Cone => (top + 1 + (spec.radius - dist).max(0), out),
        RoofKind::Spire => (top + 1 + (spec.radius - cheb).max(0) * 2, out),
        RoofKind::Hip => (top + 1 + (spec.radius - dist).clamp(0, 8), out),
        RoofKind::Gable { along_x } => {
            let ridge = if along_x { spec.cz } else { spec.cx };
            let d = if along_x {
                (z - ridge).abs()
            } else {
                (x - ridge).abs()
            };
            let dir = if along_x {
                if z < ridge { Dir::North } else { Dir::South }
            } else if x < ridge {
                Dir::West
            } else {
                Dir::East
            };
            (top + 1 + (spec.radius - d).clamp(0, 8), dir)
        }
    }
}

fn roof_cap_block(palette: &Palette) -> &'static BlockState {
    match palette.kind {
        PaletteKind::Oak => Block::DARK_OAK_PLANKS.default_state,
        PaletteKind::Spruce => Block::SPRUCE_PLANKS.default_state,
        PaletteKind::Sandstone => Block::SMOOTH_SANDSTONE.default_state,
        PaletteKind::Mangrove => Block::MANGROVE_PLANKS.default_state,
    }
}

fn mass_roof_needs_cap(spec: TowerSpec, x: i32, z: i32) -> bool {
    let dx = x - spec.cx;
    let dz = z - spec.cz;
    let dist = isqrt(dx, dz);
    match spec.roof {
        RoofKind::Crenellated => false,
        RoofKind::Hip => {
            dist <= spec.radius.saturating_sub(6).max(3)
                || (dx.abs().min(dz.abs()) == 0 && dist <= spec.radius.min(6))
        }
        RoofKind::Gable { along_x } => {
            let d = if along_x {
                (z - spec.cz).abs()
            } else {
                (x - spec.cx).abs()
            };
            d <= 2
        }
        RoofKind::Cone => dist <= 2,
        RoofKind::Spire => dx.abs().max(dz.abs()) <= 1,
    }
}

fn place_mass_roof(
    sink: &mut impl BlockSink,
    spec: TowerSpec,
    x: i32,
    z: i32,
    top: i32,
    palette: &Palette,
) {
    if palette.kind.is_desert() && !matches!(spec.roof, RoofKind::Crenellated) {
        let cap = roof_cap_block(palette);
        for y in top + 1..=top + 2 {
            sink.put(x, y, z, cap);
        }
        if on_shell(spec, x, z) {
            sink.put(x, top + 3, z, palette.brick_wall);
        }
        return;
    }
    let (roof_y, dir) = mass_roof_y(spec, x, z, top);
    match spec.roof {
        RoofKind::Crenellated => {}
        RoofKind::Spire => place_spire_pyramid(sink, spec, x, z, top, roof_y, dir, palette),
        RoofKind::Cone | RoofKind::Hip | RoofKind::Gable { .. } => {
            let cap = roof_cap_block(palette);
            if palette.kind.is_desert() {
                for y in top + 1..=roof_y {
                    sink.put(x, y, z, cap);
                }
                if on_shell(spec, x, z) {
                    sink.put(x, roof_y + 1, z, palette.brick_wall);
                }
            } else if on_shell(spec, x, z) {
                if mass_roof_needs_cap(spec, x, z) {
                    sink.put(x, roof_y, z, cap);
                } else {
                    sink.put(x, roof_y, z, stair_state(palette.roof, dir));
                }
            } else {
                // Fill the pyramid so a hip cannot leave a sky well with
                // oak rafters showing between the two slopes.
                for y in top + 1..=roof_y {
                    sink.put(x, y, z, cap);
                }
            }
        }
    }
}

/// Square-pyramid keep roof: stairs on every Chebyshev ring, equal faces, a
/// short apex finial. Interior fill under the stairs so the mass stays sealed.
fn place_spire_pyramid(
    sink: &mut impl BlockSink,
    spec: TowerSpec,
    x: i32,
    z: i32,
    top: i32,
    roof_y: i32,
    dir: Dir,
    palette: &Palette,
) {
    let dx = x - spec.cx;
    let dz = z - spec.cz;
    let dist = dx.abs().max(dz.abs());
    if dist > spec.radius {
        return;
    }
    let cap = roof_cap_block(palette);
    if palette.kind.is_desert() {
        for y in top + 1..=roof_y {
            sink.put(x, y, z, cap);
        }
        if dist == 0 {
            sink.put(x, roof_y + 1, z, palette.brick_wall);
        }
        let _ = dir;
        return;
    }
    for y in top + 1..roof_y {
        sink.put(x, y, z, cap);
    }
    if dist <= 1 {
        // A 3×3 cap under the finial so the peak is a ridge block, not a
        // slot of outward stairs facing each other (open-ridge check).
        sink.put(x, roof_y, z, cap);
        if dist == 0 {
            sink.put(x, roof_y + 1, z, palette.bricks);
            sink.put(x, roof_y + 2, z, palette.brick_wall);
            sink.put(x, roof_y + 3, z, Block::LANTERN.default_state);
        }
    } else {
        sink.put(x, roof_y, z, stair_state(palette.roof, dir));
    }
}

fn place_gate(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    height: i32,
) {
    foundation(sink, x, floor, ground, z, palette);
    let opening = (x + z) % 3 != 0;
    if opening {
        sink.put(x, floor, z, palette.path);
        clear_above(sink, x, floor + 1, floor + 3, z);
        sink.put(x, floor + 1, z, Block::IRON_BARS.default_state);
        for y in floor + 4..=floor + height {
            sink.put(x, y, z, palette.masonry(1));
        }
    } else {
        place_curtain(sink, plan, x, floor, ground, z, palette, height, false);
    }
}

fn place_gatehouse(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _column_floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let r = plan.castle.gatehouse;
    let floor = clamped_ridge(plan, r, ground);
    foundation(sink, x, floor, ground, z, palette);
    let (cx, cz) = r.center();
    let passage = match plan.castle.gate_dir {
        Dir::North | Dir::South => (x - cx).abs() <= 2,
        Dir::East | Dir::West => (z - cz).abs() <= 2,
    };
    if passage {
        sink.put(x, floor, z, palette.path);
        clear_above(sink, x, floor + 1, floor + 4, z);
        sink.put(x, floor + 1, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 2, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 3, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 4, z, Block::IRON_BARS.default_state);
        sink.put(x, floor + 5, z, palette.masonry(2));
        let enclosed = Dir::ALL
            .iter()
            .all(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()).is_shell());
        let core = enclosed;
        sink.put(x, floor + 6, z, palette.planks);
        if core {
            clear_above(sink, x, floor + 7, floor + 10, z);
            sink.put(x, floor + 6, z, palette.planks);
            interior::furnish_winch(sink, x, floor, z, enclosed);
            sink.put(x, floor + 11, z, palette.planks);
            sink.put(x, floor + 12, z, palette.masonry(2));
        } else {
            for y in floor + 7..=floor + 12 {
                sink.put(x, y, z, palette.masonry(2));
            }
        }
        sink.put(x, floor + 13, z, palette.brick_wall);
        if (x - cx).abs() + (z - cz).abs() == 0 {
            sink.put(
                x,
                floor.max(plan.heights.sea_level),
                z,
                Block::SPRUCE_PLANKS.default_state,
            );
        }
        return;
    }
    for y in floor..=floor + 12 {
        sink.put(x, y, z, palette.masonry(((x + y) as u8) & 15));
    }
    if ((x + z) & 1) == 0 {
        sink.put(x, floor + 13, z, palette.masonry(1));
        sink.put(x, floor + 14, z, palette.brick_wall);
    }
}

fn place_barbican(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let spec = TowerSpec {
        cx: plan.castle.barbican.center().0,
        cz: plan.castle.barbican.center().1,
        radius: 5,
        height: 10,
        shape: TowerShape::DShape {
            flat: plan.castle.gate_dir.opposite(),
        },
        roof: RoofKind::Crenellated,
        inner: false,
    };
    if spec.contains(x, z) {
        place_shaped_tower(sink, plan, spec, x, ground, z, palette);
    } else {
        foundation(sink, x, floor, ground, z, palette);
        for y in floor..=floor + 7 {
            sink.put(x, y, z, palette.masonry(3));
        }
        if ((x + z) & 1) == 0 {
            sink.put(x, floor + 8, z, palette.brick_wall);
        }
    }
}

fn place_keep(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _column_floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if let Some(mass) = plan.castle.keep_mass_at(x, z) {
        place_shaped_tower(sink, plan, mass.spec, x, ground, z, palette);
        return;
    }
    let r = plan.castle.keep;
    let floor = ridge_floor(plan, r);
    if palette.kind.is_desert() {
        place_desert_vault(sink, r, x, floor, ground, z, palette, 16);
        return;
    }
    foundation(sink, x, floor, ground, z, palette);
    let edge = r.on_edge(x, z);
    let top = floor + 16;
    if edge {
        let (roof_y, _) = gable_roof_y(r, x, z, top, 1);
        for y in floor..roof_y {
            sink.put(
                x,
                y,
                z,
                palette.masonry(((x.wrapping_mul(3) + y) as u8) & 15),
            );
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        }
        place_roof(sink, r, x, top, z, palette, 1);
        return;
    }
    let (roof_y, _) = gable_roof_y(r, x, z, top, 1);
    clear_above(sink, x, floor + 1, roof_y - 1, z);
    for s in 0..=4 {
        let y = floor + s * 4;
        if y < roof_y {
            sink.put(x, y, z, palette.planks);
        }
    }
    place_roof(sink, r, x, top, z, palette, 1);
}

fn place_hall(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _column_floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let hall = plan.castle.hall;
    let floor = clamped_ridge(plan, hall, ground);
    if !hall.contains(x, z) {
        if palette.kind.is_desert() {
            place_desert_vault(sink, hall.inflate(1), x, floor, ground, z, palette, 8);
            return;
        }
        foundation(sink, x, floor, ground, z, palette);
        let (roof_y, _) = gable_roof_y(hall, x, z, floor + 8, 1);
        for y in floor..roof_y {
            sink.put(x, y, z, palette.bricks);
        }
        place_roof(sink, hall, x, floor + 8, z, palette, 1);
        return;
    }
    place_gabled(sink, hall, x, floor, ground, z, palette, 8, true);
    let roof_y = if palette.kind.is_desert() {
        floor + 8
    } else {
        gable_roof_y(hall, x, z, floor + 8, 1).0
    };
    interior::furnish_hall(sink, hall, x, floor, z, roof_y, palette);
}

fn place_chapel(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _column_floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let r = plan.castle.chapel;
    let floor = clamped_ridge(plan, r, ground);
    if r.contains(x, z) {
        place_gabled(sink, r, x, floor, ground, z, palette, 8, true);
        let roof_y = if palette.kind.is_desert() {
            floor + 8
        } else {
            gable_roof_y(r, x, z, floor + 8, 1).0
        };
        interior::furnish_chapel(sink, r, x, floor, z, roof_y, palette, true);
    } else {
        foundation(sink, x, floor, ground, z, palette);
        let (cx, cz) = r.center();
        let dist = isqrt(x - cx, z - cz);
        let roof_y = floor + 8 + (4 - dist).max(0);
        let apse_edge = Dir::ALL.iter().any(|dir| {
            let nx = x + dir.dx() - cx;
            let nz = z + dir.dz() - cz;
            nx * nx + nz * nz > 16
        });
        if apse_edge {
            for y in floor..roof_y {
                sink.put(x, y, z, palette.bricks);
            }
            if (x + z) % 3 == 0 {
                sink.put(
                    x,
                    floor + 3,
                    z,
                    Block::YELLOW_STAINED_GLASS_PANE.default_state,
                );
            }
        } else {
            sink.put(x, floor, z, palette.planks);
            clear_above(sink, x, floor + 1, roof_y - 1, z);
            if dist == 0 {
                sink.put(x, floor + 1, z, palette.slab);
                sink.put(x, floor + 2, z, Block::CANDLE.default_state);
            }
        }
        if palette.kind.is_desert() {
            sink.put(x, roof_y - 1, z, roof_cap_block(palette));
            sink.put(x, roof_y, z, roof_cap_block(palette));
        } else {
            sink.put(x, roof_y, z, stair_state(palette.roof, Dir::South));
        }
    }
    let (cx, _cz) = r.center();
    let steeple = (x - cx).abs() <= 1 && (z - r.min_z).abs() <= 1;
    if steeple {
        for y in floor + 8..=floor + 20 {
            sink.put(x, y, z, palette.bricks);
        }
        if x == cx && z == r.min_z {
            sink.put(
                x,
                floor + 21,
                z,
                stair_state(palette.brick_stairs, Dir::South),
            );
            sink.put(x, floor + 22, z, Block::LANTERN.default_state);
        }
    }
}

fn place_stables(
    sink: &mut impl BlockSink,
    rect: crate::geom::Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let eaves = floor + 5;
    let (roof_y, _) = gable_roof_y(rect, x, z, eaves, 1);
    let edge = rect.on_edge(x, z);
    let open_front = z == rect.max_z && !rect.is_corner(x, z);
    if edge {
        if open_front {
            sink.put(x, floor, z, palette.path);
            for y in floor + 1..roof_y {
                sink.put(x, y, z, Block::OAK_FENCE.default_state);
            }
            if interior::gable_door_at(rect, x, z) {
                interior::place_door(sink, x, floor + 1, z, Dir::South, false);
            }
        } else {
            for y in floor..roof_y {
                sink.put(x, y, z, palette.planks);
            }
            if (x + z) % 3 == 0 {
                sink.put(x, floor + 2, z, Block::OAK_FENCE.default_state);
            }
        }
    } else {
        sink.put(x, floor, z, palette.path);
        clear_above(sink, x, floor + 1, roof_y - 1, z);
        interior::furnish_stables(sink, rect, x, floor, z, roof_y, palette);
    }
    place_roof(sink, rect, x, eaves, z, palette, 1);
}

fn place_gabled(
    sink: &mut impl BlockSink,
    rect: crate::geom::Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    wall_h: i32,
    stone: bool,
) {
    if palette.kind.is_desert() {
        place_desert_vault(sink, rect, x, floor, ground, z, palette, wall_h);
        return;
    }
    foundation(sink, x, floor, ground, z, palette);
    let eaves = floor + wall_h;
    let pitch = roof_pitch(palette);
    let (roof_y, _) = gable_roof_y_pitch(rect, x, z, eaves, 1, pitch);
    let edge = rect.on_edge(x, z);
    if edge {
        for y in floor..roof_y {
            let wall = if stone {
                palette.masonry((x.wrapping_mul(3) + z + y) as u8)
            } else {
                palette.planks
            };
            sink.put(x, y, z, wall);
        }
        if interior::gable_door_at(rect, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(rect, x, z), stone);
        } else if !rect.is_corner(x, z) && (x + z) % 4 == 0 {
            sink.put(x, floor + 2, z, Block::GLASS_PANE.default_state);
        }
    } else {
        sink.put(x, floor, z, palette.planks);
        clear_above(sink, x, floor + 1, roof_y - 1, z);
    }
    place_roof_pitched(sink, rect, x, eaves, z, palette, 1, pitch);
    clear_hill_above_roof(sink, x, roof_y, ground, z, false);
}

fn desert_room_roof_y(
    palette: &Palette,
    floor: i32,
    wall_h: i32,
    rect: crate::geom::Rect,
    x: i32,
    z: i32,
) -> i32 {
    if palette.kind.is_desert() {
        floor + wall_h
    } else {
        gable_roof_y_pitch(rect, x, z, floor + wall_h, 1, roof_pitch(palette)).0
    }
}

/// Closed sandstone barrel vault with parapets. No open ribs or missing sides.
fn place_desert_vault(
    sink: &mut impl BlockSink,
    rect: crate::geom::Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    wall_h: i32,
) {
    foundation(sink, x, floor, ground, z, palette);
    let top = floor + wall_h;
    let edge = rect.on_edge(x, z);
    let cap = roof_cap_block(palette);
    if edge {
        for y in floor..=top {
            sink.put(x, y, z, palette.masonry((x.wrapping_mul(3) + z + y) as u8));
        }
        if interior::gable_door_at(rect, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(rect, x, z), true);
        } else if !rect.is_corner(x, z) && (x + z) % 4 == 0 {
            sink.put(x, floor + 2, z, Block::GLASS.default_state);
            sink.put(x, floor + 3, z, Block::GLASS.default_state);
        }
        sink.put(x, top + 1, z, palette.brick_wall);
    } else {
        sink.put(x, floor, z, palette.planks);
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, top - 1, z, cap);
        sink.put(x, top, z, cap);
    }
    clear_hill_above_roof(sink, x, top + 1, ground, z, false);
}

/// Roof Y and stair facing for a gable over `rect`.
#[must_use]
pub fn gable_roof_y(rect: Rect, x: i32, z: i32, eaves_y: i32, overhang: i32) -> (i32, Dir) {
    gable_roof_y_pitch(rect, x, z, eaves_y, overhang, 1)
}

fn roof_pitch(palette: &Palette) -> i32 {
    match palette.kind {
        PaletteKind::Spruce => 2,
        _ => 1,
    }
}

fn gable_roof_y_pitch(
    rect: Rect,
    x: i32,
    z: i32,
    eaves_y: i32,
    overhang: i32,
    pitch: i32,
) -> (i32, Dir) {
    gable_roof_y_along(
        rect,
        x,
        z,
        eaves_y,
        overhang,
        pitch,
        rect.width() >= rect.depth(),
    )
}

fn gable_roof_y_along(
    rect: Rect,
    x: i32,
    z: i32,
    eaves_y: i32,
    overhang: i32,
    pitch: i32,
    along_x: bool,
) -> (i32, Dir) {
    let ridge = if along_x {
        rect.min_z.midpoint(rect.max_z)
    } else {
        rect.min_x.midpoint(rect.max_x)
    };
    let dist = if along_x {
        (z - ridge).abs()
    } else {
        (x - ridge).abs()
    };
    let span = if along_x { rect.depth() } else { rect.width() };
    let half = span / 2 + overhang;
    let roof_y = eaves_y + 1 + (half - dist).clamp(0, 10) * pitch.max(1);
    let roof_dir = if along_x {
        if z < ridge { Dir::North } else { Dir::South }
    } else if x < ridge {
        Dir::West
    } else {
        Dir::East
    };
    (roof_y, roof_dir)
}

/// Hip: all four sides slope in. Rise is the Chebyshev distance from the
/// nearest eave, including a 1-block overhang so walls meet the roof.
fn hip_roof_y(rect: Rect, x: i32, z: i32, eaves_y: i32, overhang: i32, pitch: i32) -> (i32, Dir) {
    let pad = overhang.max(0);
    let dx = (x - (rect.min_x - pad)).min((rect.max_x + pad) - x);
    let dz = (z - (rect.min_z - pad)).min((rect.max_z + pad) - z);
    let rise = dx.min(dz).clamp(0, 10) * pitch.max(1);
    let roof_y = eaves_y + 1 + rise;
    let roof_dir = if dx < dz {
        if (x - rect.min_x).abs() <= (rect.max_x - x).abs() {
            Dir::West
        } else {
            Dir::East
        }
    } else if (z - rect.min_z).abs() <= (rect.max_z - z).abs() {
        Dir::North
    } else {
        Dir::South
    };
    (roof_y, roof_dir)
}

/// Main gable plus a perpendicular gable through the middle third.
fn cross_gable_roof_y(
    rect: Rect,
    x: i32,
    z: i32,
    eaves_y: i32,
    overhang: i32,
    pitch: i32,
) -> (i32, Dir) {
    let along_x = rect.width() >= rect.depth();
    let (main_y, main_dir) = gable_roof_y_along(rect, x, z, eaves_y, overhang, pitch, along_x);
    let in_cross = if along_x {
        (x - rect.center().0).abs() <= (rect.width() / 4).max(2)
    } else {
        (z - rect.center().1).abs() <= (rect.depth() / 4).max(2)
    };
    if !in_cross {
        return (main_y, main_dir);
    }
    let (cross_y, cross_dir) = gable_roof_y_along(rect, x, z, eaves_y, overhang, pitch, !along_x);
    if cross_y > main_y {
        (cross_y, cross_dir)
    } else {
        (main_y, main_dir)
    }
}

fn house_roof_y(lot: &Lot, x: i32, z: i32, eaves_y: i32, pitch: i32, desert: bool) -> (i32, Dir) {
    if desert {
        return (eaves_y, Dir::South);
    }
    // WFC houses keep the roof on the wall top. An overhang of 1 would need a
    // second column, which collides with the neighbour lot.
    if lot.wfc.is_some() {
        return wfc_roof_y(lot.rect, x, z, eaves_y, pitch, lot.roof_kind(false));
    }
    match lot.roof_kind(desert) {
        HouseRoofKind::Gable => gable_roof_y_pitch(lot.rect, x, z, eaves_y, 1, pitch),
        HouseRoofKind::Hip => hip_roof_y(lot.rect, x, z, eaves_y, 1, pitch),
        HouseRoofKind::CrossGable => cross_gable_roof_y(lot.rect, x, z, eaves_y, 1, pitch),
    }
}

/// Distance-from-eave gable so both eaves sit on the wall top, even when the
/// span is even (the midpoint formula otherwise leaves one eave a step higher).
fn wfc_roof_y(
    rect: Rect,
    x: i32,
    z: i32,
    eaves_y: i32,
    pitch: i32,
    kind: HouseRoofKind,
) -> (i32, Dir) {
    let along_x = rect.width() >= rect.depth();
    let dist_z = (z - rect.min_z).min(rect.max_z - z);
    let dist_x = (x - rect.min_x).min(rect.max_x - x);
    let (dist, roof_dir) = match kind {
        HouseRoofKind::Hip => {
            let dist = dist_x.min(dist_z);
            let dir = if dist_x < dist_z {
                if (x - rect.min_x) <= (rect.max_x - x) {
                    Dir::West
                } else {
                    Dir::East
                }
            } else if (z - rect.min_z) <= (rect.max_z - z) {
                Dir::North
            } else {
                Dir::South
            };
            (dist, dir)
        }
        HouseRoofKind::CrossGable => {
            let main = if along_x { dist_z } else { dist_x };
            let cross = if along_x { dist_x } else { dist_z };
            let dist = main.max(cross);
            let dir = if dist == dist_z {
                if (z - rect.min_z) <= (rect.max_z - z) {
                    Dir::North
                } else {
                    Dir::South
                }
            } else if (x - rect.min_x) <= (rect.max_x - x) {
                Dir::West
            } else {
                Dir::East
            };
            (dist, dir)
        }
        HouseRoofKind::Gable => {
            let dist = if along_x { dist_z } else { dist_x };
            let dir = if along_x {
                if (z - rect.min_z) <= (rect.max_z - z) {
                    Dir::North
                } else {
                    Dir::South
                }
            } else if (x - rect.min_x) <= (rect.max_x - x) {
                Dir::West
            } else {
                Dir::East
            };
            (dist, dir)
        }
    };
    (eaves_y + 1 + dist.clamp(0, 10) * pitch.max(1), roof_dir)
}

fn place_roof(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    overhang: i32,
) {
    place_roof_pitched(sink, rect, x, eaves_y, z, palette, overhang, 1);
}

fn place_roof_pitched(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    overhang: i32,
    pitch: i32,
) {
    write_pitched_roof(
        sink,
        rect,
        x,
        eaves_y,
        z,
        palette,
        overhang,
        pitch,
        palette.roof,
        palette.roof_slab,
        roof_cap_block(palette),
    );
}

fn write_pitched_roof(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    overhang: i32,
    pitch: i32,
    roof: &Block,
    roof_slab: &'static BlockState,
    cap: &'static BlockState,
) {
    let along_x = rect.width() >= rect.depth();
    let ridge = if along_x {
        rect.min_z.midpoint(rect.max_z)
    } else {
        rect.min_x.midpoint(rect.max_x)
    };
    let dist = if along_x {
        (z - ridge).abs()
    } else {
        (x - ridge).abs()
    };
    let (roof_y, roof_dir) = gable_roof_y_pitch(rect, x, z, eaves_y, overhang, pitch);
    write_roof_surface(
        sink, rect, x, z, roof_y, roof_dir, dist, palette, roof, roof_slab, cap,
    );
}

fn write_roof_surface(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    z: i32,
    roof_y: i32,
    roof_dir: Dir,
    ridge_dist: i32,
    palette: &Palette,
    roof: &Block,
    roof_slab: &'static BlockState,
    cap: &'static BlockState,
) {
    // Interior ceiling only. Overwriting the shell (or the eave overhang)
    // with planks hid timber framing and turned houses into brown prisms.
    if rect.contains(x, z) && !rect.on_edge(x, z) {
        sink.put(x, roof_y - 1, z, palette.planks);
    }
    if palette.kind.is_desert() {
        sink.put(x, roof_y - 1, z, cap);
        sink.put(x, roof_y, z, cap);
        let _ = (ridge_dist, roof_dir, roof, roof_slab);
        return;
    }
    if ridge_dist <= 1 {
        sink.put(x, roof_y, z, cap);
        sink.put(x, roof_y + 1, z, roof_slab);
    } else {
        sink.put(x, roof_y, z, stair_state(roof, roof_dir));
    }
    if palette.kind == PaletteKind::Spruce {
        sink.put(x, roof_y + 1, z, Block::SNOW.default_state);
        if ridge_dist == 0 {
            sink.put(x, roof_y + 2, z, Block::SNOW.default_state);
        }
    }
}

fn place_lot_roof(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    pitch: i32,
    desert: bool,
) {
    if desert {
        place_flat_roof(sink, lot.rect, x, eaves_y, z, palette, lot.kind);
        return;
    }
    let (roof_y, roof_dir) = house_roof_y(lot, x, z, eaves_y, pitch, desert);
    let ridge_dist = if lot.wfc.is_some() {
        let (cx, cz) = lot.rect.center();
        let (ridge_y, _) = house_roof_y(lot, cx, cz, eaves_y, pitch, desert);
        ((ridge_y - roof_y).abs() / pitch.max(1)).max(0)
    } else {
        match lot.roof_kind(desert) {
            HouseRoofKind::Hip => {
                let pad = 1;
                let dx = (x - (lot.rect.min_x - pad)).min((lot.rect.max_x + pad) - x);
                let dz = (z - (lot.rect.min_z - pad)).min((lot.rect.max_z + pad) - z);
                let rise = dx.min(dz).max(0);
                let max_rise = lot.rect.width().min(lot.rect.depth()) / 2 + pad;
                (max_rise - rise).max(0)
            }
            HouseRoofKind::CrossGable => {
                let along_x = lot.rect.width() >= lot.rect.depth();
                let main = if along_x {
                    (z - lot.rect.min_z.midpoint(lot.rect.max_z)).abs()
                } else {
                    (x - lot.rect.min_x.midpoint(lot.rect.max_x)).abs()
                };
                let cross = if along_x {
                    (x - lot.rect.center().0).abs()
                } else {
                    (z - lot.rect.center().1).abs()
                };
                main.min(cross)
            }
            HouseRoofKind::Gable => {
                let along_x = lot.rect.width() >= lot.rect.depth();
                if along_x {
                    (z - lot.rect.min_z.midpoint(lot.rect.max_z)).abs()
                } else {
                    (x - lot.rect.min_x.midpoint(lot.rect.max_x)).abs()
                }
            }
        }
    };
    let (roof, roof_slab, cap) = if house_red_tile(lot, palette) {
        (
            &Block::BRICK_STAIRS,
            Block::BRICK_SLAB.default_state,
            Block::BRICKS.default_state,
        )
    } else {
        (palette.roof, palette.roof_slab, roof_cap_block(palette))
    };
    write_roof_surface(
        sink, lot.rect, x, z, roof_y, roof_dir, ridge_dist, palette, roof, roof_slab, cap,
    );
    let mut neighbor_hi = roof_y.max(eaves_y);
    for dir in Dir::ALL {
        let nx = x + dir.dx();
        let nz = z + dir.dz();
        if !lot.rect.contains(nx, nz) {
            continue;
        }
        neighbor_hi = neighbor_hi.max(house_roof_y(lot, nx, nz, eaves_y, pitch, desert).0);
    }
    for y in roof_y + 1..neighbor_hi {
        sink.put(x, y, z, stair_state(roof, roof_dir));
    }
}

fn place_house_dormer(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    pitch: i32,
    desert: bool,
) {
    let rect = lot.rect;
    if desert || !lot.has_dormers(desert) || !rect.on_edge(x, z) || rect.is_corner(x, z) {
        return;
    }
    let along_x = rect.width() >= rect.depth();
    let on_eave = if along_x {
        z == rect.min_z || z == rect.max_z
    } else {
        x == rect.min_x || x == rect.max_x
    };
    if !on_eave {
        return;
    }
    let along = if along_x {
        x - rect.min_x
    } else {
        z - rect.min_z
    };
    if along % 4 != 2 {
        return;
    }
    let (roof_y, roof_dir) = house_roof_y(lot, x, z, eaves_y, pitch, desert);
    // Closed dormer: pane in the wall plane, stair cap above so sky cannot
    // leak through the opening, side posts so the bump meets the roof.
    sink.put(x, roof_y, z, Block::GLASS_PANE.default_state);
    sink.put(x, roof_y + 1, z, palette.log);
    sink.put(x, roof_y + 2, z, stair_state(palette.roof, roof_dir));
    let side = if along_x { Dir::East } else { Dir::South };
    for dir in [side, side.opposite()] {
        let sx = x + dir.dx();
        let sz = z + dir.dz();
        if rect.on_edge(sx, sz) {
            sink.put(sx, roof_y + 1, sz, palette.log);
            sink.put(sx, roof_y + 2, sz, stair_state(palette.roof, roof_dir));
        }
    }
}

fn place_wfc_dormer(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    pitch: i32,
) {
    let rect = lot.rect;
    if !rect.on_edge(x, z) || rect.is_corner(x, z) {
        return;
    }
    let (roof_y, roof_dir) = house_roof_y(lot, x, z, eaves_y, pitch, false);
    // Keep the roof surface; the cap sits on it so the dormer cannot open a
    // hole or float beside the wall.
    sink.put(x, roof_y + 1, z, palette.log);
    sink.put(x, roof_y + 2, z, stair_state(palette.roof, roof_dir));
}

fn house_stone_ground(lot: &Lot) -> bool {
    matches!(
        lot.kind,
        BuildingKind::Townhouse
            | BuildingKind::Timber
            | BuildingKind::Tavern
            | BuildingKind::Cottage
    ) && lot.seed % 3 == 0
}

fn house_red_tile(lot: &Lot, palette: &Palette) -> bool {
    palette.kind == PaletteKind::Oak
        && matches!(
            lot.kind,
            BuildingKind::Townhouse | BuildingKind::Timber | BuildingKind::Tavern
        )
        && lot.seed % 5 == 0
}

fn house_plaster(lot: &Lot, palette: &Palette) -> &'static BlockState {
    match (lot.seed % 7) as u8 {
        0 => Block::WHITE_TERRACOTTA.default_state,
        1 => Block::LIGHT_GRAY_TERRACOTTA.default_state,
        2 => Block::YELLOW_TERRACOTTA.default_state,
        3 => Block::ORANGE_TERRACOTTA.default_state,
        4 => Block::BROWN_TERRACOTTA.default_state,
        5 => Block::RED_TERRACOTTA.default_state,
        _ => palette.infill((lot.seed as u8) & 7),
    }
}

fn place_flat_roof(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    eaves_y: i32,
    z: i32,
    palette: &Palette,
    kind: BuildingKind,
) {
    if rect.contains(x, z) && !rect.on_edge(x, z) {
        sink.put(x, eaves_y - 1, z, palette.planks);
    }
    sink.put(x, eaves_y, z, palette.planks);
    if matches!(
        kind,
        BuildingKind::Church | BuildingKind::Townhouse | BuildingKind::Tavern
    ) {
        place_dome(sink, rect, x, eaves_y, z, palette);
    }
}

fn place_dome(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    base_y: i32,
    z: i32,
    palette: &Palette,
) {
    let (cx, cz) = rect.center();
    let r = (rect.width().min(rect.depth()) / 3).clamp(3, 5);
    let dx = x - cx;
    let dz = z - cz;
    let d2 = dx * dx + dz * dz;
    if d2 > r * r {
        return;
    }
    let h = ((r * r - d2) as f64).sqrt() as i32;
    let shell = h.max(1);
    if d2 >= (r - 1) * (r - 1) || shell <= 2 {
        for y in shell..=shell + 1 {
            sink.put(x, base_y + y, z, palette.bricks);
        }
    } else {
        sink.put(x, base_y + shell, z, palette.bricks);
        sink.put(x, base_y + shell + 1, z, palette.slab);
    }
}

fn place_rose_window(sink: &mut impl BlockSink, x: i32, floor: i32, z: i32, cz: i32) {
    let cy = floor + 13;
    let radius = 7;
    for y in cy - radius..=cy + radius {
        let dy = y - cy;
        let dz = z - cz;
        let d2 = dy * dy + dz * dz;
        if d2 > radius * radius {
            continue;
        }
        // Recessed stone surround, calcite tracery, 16 petals, graded glass.
        let surround = d2 >= 36;
        let outer = !surround && d2 >= 25;
        let oculus_ring = (4..=8).contains(&d2);
        let oculus = d2 <= 3;
        let ady = dy.abs();
        let adz = dz.abs();
        let spoke = !oculus
            && !outer
            && !surround
            && (ady == 0
                || adz == 0
                || ady == adz
                || ady * 2 == adz
                || adz * 2 == ady
                || ady * 3 == adz * 2
                || adz * 3 == ady * 2);
        let glass = if oculus || (dy >= 0 && dz >= 0) {
            Block::PURPLE_STAINED_GLASS.default_state
        } else if dy >= 0 && dz < 0 {
            Block::BLUE_STAINED_GLASS.default_state
        } else if dy < 0 && dz < 0 {
            Block::YELLOW_STAINED_GLASS.default_state
        } else {
            Block::RED_STAINED_GLASS.default_state
        };
        sink.put(
            x,
            y,
            z,
            if surround {
                Block::STONE_BRICKS.default_state
            } else if outer || oculus_ring || spoke {
                Block::CALCITE.default_state
            } else {
                glass
            },
        );
    }
}

fn clear_hill_above_roof(
    sink: &mut impl BlockSink,
    x: i32,
    roof_y: i32,
    ground: i32,
    z: i32,
    keep_chimney: bool,
) {
    if ground <= roof_y {
        return;
    }
    if keep_chimney {
        // Keep the 4-block stack + campfire; air hillside fill above it.
        clear_above(sink, x, roof_y + 5, ground + 2, z);
        return;
    }
    clear_above(sink, x, roof_y + 1, ground + 2, z);
}

fn place_flag_plinth(sink: &mut impl BlockSink, plan: &TownPlan, x: i32, ground: i32, z: i32) {
    let (fx, fz) =
        crate::fortress::layout_for_plan(plan, x, z).map_or(plan.castle.flag, |layout| layout.flag);
    sink.put(x, ground, z, Block::STONE_BRICKS.default_state);
    clear_above(sink, x, ground + 1, ground + 12, z);
    if x == fx && z == fz {
        for y in 1..=crate::siege::FLAG_MAST_FENCES {
            sink.put(x, ground + y, z, Block::OAK_FENCE.default_state);
        }
        let owner = crate::siege::TownOwner::kingdom(&crate::faction::KingdomId::for_cell(
            plan.origin.cell_x,
            plan.origin.cell_z,
        ));
        sink.put(
            x,
            ground + crate::siege::FLAG_MAST_FENCES + 1,
            z,
            crate::siege::owner_banner(&owner).default_state,
        );
        place_flag_panel(sink, plan, x, ground, z, &owner);
        place_flag_braziers(sink, plan, x, ground, z);
    } else {
        sink.put(x, ground + 1, z, Block::STONE_PRESSURE_PLATE.default_state);
    }
}

fn flag_panel_axes(plan: &TownPlan, fx: i32, fz: i32) -> (i32, i32, i32, i32) {
    let (kx, kz) = crate::fortress::layout_for_plan(plan, fx, fz).map_or_else(
        || plan.castle.keep.center(),
        |layout| (layout.keep.cx, layout.keep.cz),
    );
    let dx = (fx - kx).signum();
    let dz = (fz - kz).signum();
    if dx.abs() >= dz.abs() {
        (if dx == 0 { 1 } else { dx }, 0, 0, 1)
    } else {
        (0, dz, 1, 0)
    }
}

fn place_flag_panel(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    fx: i32,
    ground: i32,
    fz: i32,
    owner: &crate::siege::TownOwner,
) {
    let (dx, dz, px, pz) = flag_panel_axes(plan, fx, fz);
    let wool = crate::siege::owner_wool(owner).default_state;
    let base_y = ground + crate::siege::FLAG_MAST_FENCES;
    let half = crate::siege::FLAG_PANEL_WIDTH / 2;
    for row in 0..crate::siege::FLAG_PANEL_HEIGHT {
        for col in -half..=half {
            sink.put(fx + dx + col * px, base_y + row, fz + dz + col * pz, wool);
        }
    }
}

fn place_flag_braziers(sink: &mut impl BlockSink, plan: &TownPlan, fx: i32, ground: i32, fz: i32) {
    let off = crate::siege::FLAG_BRAZIER_OFFSET;
    for (dx, dz) in [(-off, -off), (-off, off), (off, -off), (off, off)] {
        let x = fx + dx;
        let z = fz + dz;
        // Keep palms / garden timber; a brazier clear here left floating crowns.
        if matches!(
            plan.occ.kind(x, z),
            CellKind::Green
                | CellKind::Orchard
                | CellKind::Farm
                | CellKind::FarmEdge
                | CellKind::Hedge
                | CellKind::Building
        ) {
            continue;
        }
        sink.put(x, ground, z, Block::STONE_BRICKS.default_state);
        sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
        clear_above(sink, x, ground + 2, ground + 4, z);
    }
}

/// Dirt and stone under a hillside column so iso and elevation can show the slope.
fn fill_hill_skirt(sink: &mut impl BlockSink, x: i32, y: i32, z: i32) {
    let min = sink.floor_min().max(y - 48);
    for yy in min..y {
        let block = if (y - yy) <= 2 {
            Block::DIRT.default_state
        } else {
            Block::STONE.default_state
        };
        sink.put(x, yy, z, block);
    }
}

/// 3-wide paved lanes plus a small gate yard; the rest of the bailey stays grass or dirt.
fn place_fortress_court(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let y = plan.heights.height(x, z).max(plan.heights.sea_level + 2);
    fill_hill_skirt(sink, x, y, z);
    if y > ground {
        for yy in ground..y {
            sink.put(x, yy, z, Block::DIRT.default_state);
        }
    } else if y < ground {
        clear_above(sink, x, y + 1, ground, z);
    }
    let mix = (x.wrapping_mul(5) + z.wrapping_mul(2)).unsigned_abs() % 5;
    let paved = fortress_court_paved(plan, x, z);
    let block = if paved {
        match mix {
            0 => palette.gravel,
            1 => palette.cobble,
            _ => palette.path,
        }
    } else {
        match mix {
            0 => Block::COARSE_DIRT.default_state,
            1 => Block::DIRT.default_state,
            _ => palette.grass,
        }
    };
    sink.put(x, y, z, block);
    terrace_edge(sink, plan, x, y, z, palette);
    clear_above(sink, x, y + 1, y + 3, z);
    if paved {
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            if !fortress_court_paved(plan, nx, nz) {
                continue;
            }
            let ny = plan.heights.height(nx, nz).max(plan.heights.sea_level + 2);
            if y >= ny + 2 {
                sink.put(x, y + 1, z, stair_state(palette.cobble_stairs, dir));
                break;
            }
        }
    }
}

fn fortress_court_paved(plan: &TownPlan, x: i32, z: i32) -> bool {
    let Some(layout) = crate::fortress::layout_for_plan(plan, x, z) else {
        return false;
    };
    let (gx, gz) = layout.gate;
    let inward = layout.gate_dir.opposite();
    let along = inward.dx() * (x - gx) + inward.dz() * (z - gz);
    let across = inward.dz() * (x - gx) - inward.dx() * (z - gz);
    if (0..=6).contains(&along) && across.abs() <= 4 {
        return true;
    }
    let hall = layout.hall.center();
    let keep = (layout.keep.cx, layout.keep.cz);
    let chapel = layout.chapel.center();
    let barracks = layout.barracks.center();
    thick_lane(x, z, (gx, gz), hall, 1)
        || thick_lane(x, z, hall, keep, 1)
        || thick_lane(x, z, (gx, gz), keep, 1)
        || thick_lane(x, z, hall, chapel, 1)
        || thick_lane(x, z, hall, barracks, 1)
}

fn thick_lane(x: i32, z: i32, a: (i32, i32), b: (i32, i32), half: i32) -> bool {
    bresenham(a.0, a.1, b.0, b.1)
        .iter()
        .any(|&(px, pz)| (x - px).abs() <= half && (z - pz).abs() <= half)
}

fn court_surface_kind(state: &BlockState) -> Option<bool> {
    let id = Block::from_state_id(state.id).id;
    if id == Block::DIRT_PATH.id || id == Block::GRAVEL.id || id == Block::COBBLESTONE.id {
        Some(true)
    } else if id == Block::GRASS_BLOCK.id || id == Block::DIRT.id || id == Block::COARSE_DIRT.id {
        Some(false)
    } else {
        None
    }
}

fn place_court(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    let mix = (x * 5 + z * 2).unsigned_abs() % 5;
    let block = match mix {
        0 => palette.gravel,
        1 => palette.cobble,
        _ => palette.path,
    };
    sink.put(x, ground, z, block);
    clear_above(sink, x, ground + 1, ground + 3, z);
    if mix == 4 && (x + z) % 17 == 0 {
        sink.put(x, ground + 1, z, Block::LANTERN.default_state);
    }
}

fn place_moat(sink: &mut impl BlockSink, plan: &TownPlan, x: i32, ground: i32, z: i32) {
    let (gx, gz) = plan.castle.gatehouse.center();
    let toward_gate = (x - gx).abs() <= 4 && (z - gz).abs() <= 10;
    if toward_gate {
        sink.put(
            x,
            ground.max(plan.heights.sea_level),
            z,
            Block::SPRUCE_PLANKS.default_state,
        );
        clear_above(sink, x, ground + 1, ground + 3, z);
        return;
    }
    let water_y = ground.min(plan.heights.sea_level);
    sink.put(x, water_y - 1, z, Block::DIRT.default_state);
    sink.put(x, water_y, z, Block::WATER.default_state);
    if ground < plan.heights.sea_level {
        for y in ground + 1..=plan.heights.sea_level {
            sink.put(x, y, z, Block::WATER.default_state);
        }
    }
    clear_above(
        sink,
        x,
        plan.heights.sea_level.max(ground) + 1,
        ground + 4,
        z,
    );
}

fn place_building(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let wet_stilt = plan.palette.is_stilt() && column_is_wet(ground, plan.heights.sea_level);
    let floor = living_floor(plan, lot, x, z, ground);
    if lot.kind == BuildingKind::Blacksmith
        && plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold)
    {
        place_stronghold_forge(sink, lot, x, floor, ground, z, palette);
        if !wet_stilt {
            widen_piling(sink, plan, x, floor, ground, z, palette);
            shave_wall_foundation(sink, plan, lot, x, floor, ground, z, palette);
        }
        return;
    }
    if lot.wfc.is_some() {
        place_house(sink, plan, lot, x, floor, ground, z, palette);
        if lot
            .wfc
            .as_ref()
            .is_some_and(|wfc| wfc.archetype == WfcArchetype::Workshop)
            && x == lot.rect.center().0
            && z == lot.rect.center().1
        {
            sink.put(x, floor + 1, z, Block::ANVIL.default_state);
            sink.put(x, floor + 2, z, Block::CAMPFIRE.default_state);
        }
        if !wet_stilt {
            widen_piling(sink, plan, x, floor, ground, z, palette);
            shave_wall_foundation(sink, plan, lot, x, floor, ground, z, palette);
        }
        return;
    }
    match lot.kind {
        BuildingKind::Watermill => place_watermill(sink, plan, lot, x, floor, ground, z, palette),
        BuildingKind::Barn if lot.rect.width() <= 9 && lot.rect.depth() <= 8 => {
            place_staddle_granary(sink, plan, lot, x, floor, ground, z, palette);
        }
        BuildingKind::Winepress => place_winepress(sink, plan, lot, x, floor, ground, z, palette),
        BuildingKind::Windmill => place_windmill(sink, lot, x, floor, ground, z, palette),
        BuildingKind::Church => place_town_church(sink, lot, x, floor, ground, z, palette),
        BuildingKind::Chapel => place_pilgrim_chapel(sink, lot, x, floor, ground, z, palette),
        BuildingKind::StaveChurch => place_stave_church(sink, lot, x, floor, ground, z, palette),
        BuildingKind::Monastery => place_monastery(sink, lot, x, floor, ground, z, palette),
        BuildingKind::Watchtower => place_watchtower(sink, plan, lot, x, floor, ground, z, palette),
        BuildingKind::Outpost if plan.has_scene(x, z, crate::scenes::SceneKind::RuinedCastle) => {
            place_ruined_keep(sink, plan, lot, x, floor, ground, z, palette);
        }
        BuildingKind::Outpost => place_outpost(sink, plan, lot, x, floor, ground, z, palette),
        BuildingKind::Cathedral => place_cathedral(sink, lot, x, floor, ground, z, palette),
        BuildingKind::BellTower => place_bell_tower(sink, lot, x, floor, ground, z, palette),
        BuildingKind::Stall => place_stall(sink, lot, x, ground, z, palette),
        BuildingKind::TownHall => place_town_hall(sink, plan, lot, x, floor, ground, z, palette),
        BuildingKind::Blacksmith => {
            place_house(sink, plan, lot, x, floor, ground, z, palette);
            if x == lot.rect.center().0 && z == lot.rect.center().1 {
                sink.put(x, floor + 1, z, Block::ANVIL.default_state);
                sink.put(x, floor + 2, z, Block::CAMPFIRE.default_state);
            }
        }
        _ => place_house(sink, plan, lot, x, floor, ground, z, palette),
    }
    if !wet_stilt {
        widen_piling(sink, plan, x, floor, ground, z, palette);
        shave_wall_foundation(sink, plan, lot, x, floor, ground, z, palette);
    }
}

fn place_staddle_granary(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let floor = (floor + 2).clamp(ground - MAX_CUT, ground + MAX_CUT_FILL);
    place_house(sink, plan, lot, x, floor, ground, z, palette);
    let r = lot.rect;
    if ground >= floor {
        return;
    }
    let staddle = r.is_corner(x, z) || (r.on_edge(x, z) && (x + z).rem_euclid(3) == 0);
    if staddle {
        for y in ground..floor {
            sink.put(x, y, z, palette.cobble);
        }
        return;
    }
    // Fence, not air: watertight treats the crawl-space as closed, and the
    // cobble corner posts still read as staddle stones from the outside.
    for y in ground..floor {
        sink.put(x, y, z, palette.fence);
    }
}

fn wfc_role(lot: &Lot, x: i32, z: i32) -> Option<ModuleRole> {
    lot.wfc.as_ref().and_then(|wfc| wfc.role_at(x, z, lot.rect))
}

fn house_pitch(lot: &Lot, palette: &Palette) -> i32 {
    lot.wfc
        .as_ref()
        .map_or_else(|| roof_pitch(palette), |wfc| i32::from(wfc.pitch).max(1))
}

fn place_house(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    place_house_in(sink, Some(plan), lot, x, floor, ground, z, palette);
}

fn place_house_in(
    sink: &mut impl BlockSink,
    plan: Option<&TownPlan>,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.map_or(63, |p| p.heights.sea_level);
    let wet_stilt = palette.kind.is_stilt() && column_is_wet(ground, sea);
    let exterior = if wet_stilt {
        ground
    } else {
        plan.map_or(ground, |p| {
            lowest_adjacent_outside(sink, p, lot, x, z, ground, floor)
        })
    };
    if wet_stilt {
        place_stilt_post(sink, lot, x, floor, ground, z, palette);
        // Perimeter stays posts + air/water so the undercroft reads as
        // stilts. Interior crawl is fenced so the watertight flood cannot
        // enter the living deck from below.
        if !lot.rect.on_edge(x, z) {
            let bed = (floor - 8).max(ground.min(sea)).max(sink.floor_min() + 2);
            for y in bed + 1..floor {
                if sink
                    .get(x, y, z)
                    .is_none_or(pumpkin_data::BlockState::is_air)
                {
                    sink.put(x, y, z, palette.fence);
                }
            }
        }
    } else {
        foundation_capped(sink, x, floor, ground, z, palette, exterior, false);
    }
    let r = lot.rect;
    let wall_h = lot.wall_h();
    let eaves = floor + wall_h;
    let desert = palette.kind == PaletteKind::Sandstone;
    let nordic = palette.kind.is_nordic();
    let pitch = house_pitch(lot, palette);
    let (roof_y, _) = house_roof_y(lot, x, z, eaves, pitch, desert);
    let timber = (lot.kind.timber_frame() || lot.wfc.is_some()) && !desert;
    let stone_ground = house_stone_ground(lot)
        || wfc_role(lot, x, z).is_some_and(|role| {
            matches!(
                role,
                ModuleRole::PlinthBay | ModuleRole::Chimney | ModuleRole::Corner
            )
        });
    let plaster = house_plaster(lot, palette);
    let mix = ((x.wrapping_mul(5) + z.wrapping_mul(11) + lot.id as i32) as u8).wrapping_add(3);
    let edge = r.on_edge(x, z);
    let front = is_front(lot, x, z);
    let role = wfc_role(lot, x, z);
    let steep = floor > exterior + MAX_CUT_FILL || ground > floor + MAX_CUT;
    let door = role.map_or_else(
        || front && x == door_x(lot) && z == door_z(lot),
        ModuleRole::is_door,
    );
    let wall_top = if desert { eaves } else { roof_y.max(eaves) };
    if edge {
        sink.put(x, floor, z, palette.house_stone(mix));
        sink.put(
            x,
            floor + 1,
            z,
            if stone_ground {
                palette.house_stone(mix.wrapping_add(1))
            } else {
                palette.house_stone(mix.wrapping_add(2))
            },
        );
        for y in floor + 2..=wall_top {
            let dy = y - floor;
            let storey_seam = !desert && dy % 4 == 0;
            let stud = match lot.facing {
                Dir::North | Dir::South => (x - r.min_x) % 3 == 0,
                Dir::East | Dir::West => (z - r.min_z) % 3 == 0,
            };
            let window = !steep
                && role.map_or_else(
                    || window_here(lot, x, z, dy),
                    |role| role.is_window() && (dy == 3 || dy == 7 || dy == 10) && y < eaves,
                );
            let b = if desert {
                if window {
                    Block::GLASS_PANE.default_state
                } else {
                    palette.house_stone((mix.wrapping_add(y as u8)) % 8)
                }
            } else if role.is_some_and(ModuleRole::is_chimney) {
                palette.cobble
            } else if r.is_corner(x, z)
                || role.is_some_and(ModuleRole::is_post)
                || storey_seam
                || (timber && stud)
                || role.is_some_and(ModuleRole::is_beam) && stud
            {
                palette.log
            } else if window {
                Block::GLASS_PANE.default_state
            } else if timber {
                plaster
            } else if lot.kind == BuildingKind::Blacksmith
                || lot.kind == BuildingKind::Barn
                || lot.kind == BuildingKind::Watermill
                || lot.kind == BuildingKind::Winepress
                || lot.kind == BuildingKind::Monastery
                || lot.kind == BuildingKind::Cathedral
                || lot.kind == BuildingKind::ChapterHouse
            {
                palette.house_stone((mix.wrapping_add(y as u8)) % 8)
            } else {
                palette.planks
            };
            sink.put(x, y, z, b);
        }
        if role.is_some_and(|role| role == ModuleRole::WallArch) && !door && !steep {
            sink.put(x, floor + 2, z, Block::GLASS.default_state);
            sink.put(x, floor + 3, z, Block::GLASS.default_state);
            sink.put(x, floor + 4, z, palette.house_stone(mix));
        }
        if role.is_some_and(|role| role == ModuleRole::WallLattice) && !door && !steep {
            sink.put(x, floor + 2, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 3, z, Block::IRON_BARS.default_state);
        }
        if role.is_some_and(|role| role == ModuleRole::WallStave) {
            for y in floor..=wall_top {
                sink.put(x, y, z, palette.log);
            }
        }
        if door {
            interior::place_door(
                sink,
                x,
                floor + 1,
                z,
                lot.facing,
                nordic || palette.kind.is_stilt(),
            );
            if palette.kind.is_stilt() {
                let dx = lot.facing.dx();
                let dz = lot.facing.dz();
                for i in 1..=3 {
                    let sy = floor - i;
                    if sy < floor - 3 {
                        break;
                    }
                    sink.put(
                        x + dx * i,
                        sy,
                        z + dz * i,
                        stair_state(palette.stairs, lot.facing),
                    );
                }
            }
            sink.put(
                x,
                floor + 3,
                z,
                if desert {
                    palette.house_stone(mix)
                } else {
                    palette.log
                },
            );
            if lot.kind == BuildingKind::Tavern
                && let Some(plan) = plan
            {
                let sx = x + lot.facing.dx();
                let sz = z + lot.facing.dz();
                put_front_sign(sink, plan, sx, floor + 3, sz, palette);
            }
        } else if lot.wfc.is_none()
            && front
            && !r.is_corner(x, z)
            && (x.wrapping_mul(7) + z + lot.id as i32) % 8 == 0
            && let Some(plan) = plan
        {
            let sx = x + lot.facing.dx();
            let sz = z + lot.facing.dz();
            put_front_sign(sink, plan, sx, floor + 2, sz, palette);
        }
        if !steep
            && ((front && !door && (x + z) % 4 == 1) || role.is_some_and(ModuleRole::is_shutter))
        {
            sink.put(x, floor + 2, z, Block::OAK_TRAPDOOR.default_state);
        }
        if r.is_corner(x, z) || role.is_some_and(ModuleRole::is_post) {
            for y in floor..=wall_top {
                sink.put(
                    x,
                    y,
                    z,
                    if desert {
                        palette.house_stone(mix)
                    } else {
                        palette.log
                    },
                );
            }
        }
        if desert {
            sink.put(x, eaves + 1, z, palette.brick_wall);
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 1, z);
        let shore = plan.is_some_and(|p| {
            !p.palette.is_stilt()
                && p.heights.mean(
                    lot.rect.min_x,
                    lot.rect.min_z,
                    lot.rect.max_x,
                    lot.rect.max_z,
                ) <= sea + 16
        });
        let fill_from = if shore && ground <= sea + 16 {
            ground.min(sea).min(floor).max(sink.floor_min() + 2)
        } else if shore {
            ground.min(floor).max(sink.floor_min() + 2)
        } else {
            (floor - MAX_CUT_FILL)
                .max(ground.min(floor))
                .max(sink.floor_min() + 2)
        };
        for y in fill_from..floor {
            if sink
                .get(x, y, z)
                .is_none_or(pumpkin_data::BlockState::is_air)
            {
                sink.put(x, y, z, palette.planks);
            }
        }
        sink.put(x, floor, z, palette.planks);
        if let Some(plan) = plan {
            place_split_level_step(sink, plan, lot, x, floor, z, palette);
        }
        for s in 1..lot.stories() {
            let y = floor + s * 4;
            if y < roof_y {
                sink.put(x, y, z, palette.planks);
            }
        }
        if let Some(role) = role {
            interior::furnish_wfc_cell(
                sink,
                role,
                x,
                floor,
                z,
                roof_y,
                lot.stories(),
                palette,
                lot.facing,
            );
        } else {
            interior::furnish_house(
                sink,
                lot.kind,
                r,
                x,
                floor,
                z,
                roof_y,
                lot.stories(),
                palette,
            );
        }
        if lot.kind == BuildingKind::Barn
            && let Some(plan) = plan
            && plan.has_scene(x, z, crate::scenes::SceneKind::RoadsideInn)
        {
            let loft = plan
                .heights
                .mean(r.min_x, r.min_z, r.max_x, r.max_z)
                .max(plan.heights.sea_level + 2)
                + 4;
            if (x + z) % 4 == 0 {
                sink.put(x, loft, z, Block::HAY_BLOCK.default_state);
            }
        }
    }
    place_lot_roof(sink, lot, x, eaves, z, palette, pitch, desert);
    // Hillside cut must run before the dormer bump: it airs roof_y+1..ground,
    // which would otherwise strip the stair cap and leave a pane as the top.
    let keep_chimney = (r.is_corner(x, z) && !front && lot.wfc.is_none())
        || role.is_some_and(ModuleRole::is_chimney);
    if !matches!(
        lot.kind,
        BuildingKind::Cottage
            | BuildingKind::Timber
            | BuildingKind::Townhouse
            | BuildingKind::Longhouse
            | BuildingKind::Blacksmith
            | BuildingKind::Windmill
    ) {
        clear_hill_above_roof(sink, x, roof_y, ground, z, keep_chimney);
    }
    if !desert {
        if lot
            .wfc
            .as_ref()
            .is_some_and(|wfc| wfc.roof_at(x, z, lot.rect) == RoofPiece::Dormer)
        {
            place_wfc_dormer(sink, lot, x, eaves, z, palette, pitch);
        } else if lot.wfc.is_none() {
            place_house_dormer(sink, lot, x, eaves, z, palette, pitch, desert);
        }
    }
    if edge && !desert && !wet_stilt {
        let gable_top = roof_y.max(eaves);
        for y in floor + 2..=gable_top {
            let here_air = sink
                .get(x, y, z)
                .is_none_or(pumpkin_data::BlockState::is_air);
            let below_solid = sink.get(x, y - 1, z).is_some_and(|state| !state.is_air());
            let above_solid = sink.get(x, y + 1, z).is_some_and(|state| !state.is_air());
            if here_air && below_solid && above_solid {
                sink.put(x, y, z, palette.log);
            }
        }
    }
    if role.is_some_and(ModuleRole::is_chimney)
        || (lot.wfc.is_none() && r.is_corner(x, z) && !front)
    {
        for y in roof_y..=roof_y + 3 {
            sink.put(x, y, z, palette.house_stone(mix));
        }
        sink.put(x, roof_y + 4, z, Block::CAMPFIRE.default_state);
    }
    if door {
        sink.put(x, floor + 4, z, Block::LANTERN.default_state);
    }
}

fn place_split_level_step(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    z: i32,
    palette: &Palette,
) {
    let r = lot.rect;
    for dir in Dir::ALL {
        let nx = x + dir.dx();
        let nz = z + dir.dz();
        if !r.contains(nx, nz) {
            continue;
        }
        let ng = snap_through_canopy(
            sink,
            nx,
            floor + 8,
            nz,
            plan.heights.height(nx, nz).saturating_sub(1),
        )
        .max(sink.floor_min() + 3);
        let nf = living_floor(plan, lot, nx, nz, ng);
        let step = floor - nf;
        // Only a 1-2 block terrace. A raw planner-vs-snap gap used to dump
        // 20-78 planks up the column and read as the living floor.
        if (1..=CONTOUR_TERRACE).contains(&step) {
            for y in nf + 1..floor {
                sink.put(x, y, z, palette.planks);
            }
        }
        if step == CONTOUR_TERRACE {
            sink.put(x, floor + 1, z, stair_state(palette.cobble_stairs, dir));
            return;
        }
        if nf > floor && nf - floor <= CONTOUR_TERRACE {
            sink.put(x, floor + 1, z, palette.cobble);
        }
    }
}

fn door_x(lot: &Lot) -> i32 {
    match lot.facing {
        Dir::North | Dir::South => lot.rect.center().0,
        Dir::West => lot.rect.min_x,
        Dir::East => lot.rect.max_x,
    }
}

fn door_z(lot: &Lot) -> i32 {
    match lot.facing {
        Dir::East | Dir::West => lot.rect.center().1,
        Dir::North => lot.rect.min_z,
        Dir::South => lot.rect.max_z,
    }
}

fn window_here(lot: &Lot, x: i32, z: i32, dy: i32) -> bool {
    if lot.rect.is_corner(x, z) {
        return false;
    }
    let along = match lot.facing {
        Dir::North | Dir::South => x - lot.rect.min_x,
        Dir::East | Dir::West => z - lot.rect.min_z,
    };
    (dy == 3 || dy == 7 || dy == 10) && along % 3 == 1
}

fn place_monastery(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    place_gabled(sink, lot.rect, x, floor, ground, z, palette, 9, true);
    let roof_y = desert_room_roof_y(palette, floor, 9, lot.rect, x, z);
    interior::furnish_chapel(sink, lot.rect, x, floor, z, roof_y, palette, true);
    let (cx, _) = lot.rect.center();
    let bellcote = (x - cx).abs() <= 1 && (z - lot.rect.min_z).abs() <= 1;
    if bellcote {
        for y in floor + 9..=floor + 14 {
            sink.put(x, y, z, palette.bricks);
        }
        if x == cx && z == lot.rect.min_z {
            sink.put(x, floor + 15, z, Block::LANTERN.default_state);
        }
    }
}

fn watchtower_stair_index(r: Rect, x: i32, z: i32) -> Option<(i32, Dir)> {
    let x0 = r.min_x + 1;
    let z0 = r.min_z + 1;
    let x1 = r.min_x + 2;
    let z1 = r.min_z + 2;
    if x == x0 && z == z0 {
        Some((0, Dir::East))
    } else if x == x1 && z == z0 {
        Some((1, Dir::South))
    } else if x == x1 && z == z1 {
        Some((2, Dir::West))
    } else if x == x0 && z == z1 {
        Some((3, Dir::North))
    } else {
        None
    }
}

fn place_watchtower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold) {
        place_war_tower(sink, lot, x, floor, ground, z, palette);
        return;
    }
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let top = floor + lot.kind.wall_h();
    let pitch = roof_pitch(palette);
    let lookout = z == r.max_z;
    let (roof_y, _) = gable_roof_y_pitch(r, x, z, top, 0, pitch);
    let edge = r.on_edge(x, z);
    let (cx, cz) = r.center();
    if edge {
        let wall_top = if lookout { top } else { roof_y - 1 };
        for y in floor..=wall_top {
            let mix = ((x.wrapping_mul(5) + y) as u8) & 15;
            sink.put(
                x,
                y,
                z,
                if y <= floor + 4 {
                    palette.cobble
                } else {
                    palette.masonry(mix)
                },
            );
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && (x + z) % 4 == 0 {
            sink.put(x, floor + 5, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 6, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 10, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 11, z, Block::IRON_BARS.default_state);
        }
        if lookout {
            sink.put(x, top + 1, z, palette.path);
            if ((x + z) & 1) == 0 {
                sink.put(x, top + 2, z, palette.masonry(1));
                sink.put(x, top + 3, z, palette.brick_wall);
            } else {
                sink.put(x, top + 2, z, palette.brick_wall);
            }
            if x == cx {
                sink.put(x, top + 1, z, Block::CAMPFIRE.default_state);
                sink.put(x, top + 2, z, palette.brick_wall);
            }
            if r.is_corner(x, z) {
                sink.put(x, top + 4, z, Block::RED_BANNER.default_state);
            }
        } else {
            place_roof_pitched(sink, r, x, top, z, palette, 0, pitch);
            if r.is_corner(x, z) {
                sink.put(x, roof_y + 2, z, Block::RED_BANNER.default_state);
            }
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, palette.planks);
        sink.put(x, floor + 4, z, palette.planks);
        sink.put(x, floor + 8, z, palette.planks);
        sink.put(x, floor + 12, z, palette.planks);
        sink.put(x, top, z, palette.planks);
        if let Some((idx, dir)) = watchtower_stair_index(r, x, z) {
            for y in floor + 1..top {
                if (y - floor - 1).rem_euclid(4) == idx {
                    sink.put(x, y, z, stair_state(&Block::OAK_STAIRS, dir));
                }
            }
        } else if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::LANTERN.default_state);
            sink.put(x, floor + 5, z, Block::LANTERN.default_state);
            sink.put(x, floor + 9, z, Block::LANTERN.default_state);
            sink.put(x, floor + 13, z, Block::LANTERN.default_state);
        }
        interior::furnish_watchtower(sink, r, x, floor, z, top, palette);
        if lookout {
            sink.put(x, top, z, palette.path);
            if x == cx {
                sink.put(x, top + 1, z, Block::GLOWSTONE.default_state);
            }
        } else {
            place_roof_pitched(sink, r, x, top, z, palette, 0, pitch);
        }
    }
}

fn place_pilgrim_chapel(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    place_gabled(sink, lot.rect, x, floor, ground, z, palette, 7, true);
    let roof_y = desert_room_roof_y(palette, floor, 7, lot.rect, x, z);
    interior::furnish_chapel(sink, lot.rect, x, floor, z, roof_y, palette, true);
    let (cx, cz) = lot.rect.center();
    if (z - cz).abs() <= 1 && x == lot.rect.min_x {
        for y in floor + 7..=floor + 12 {
            sink.put(x, y, z, palette.bricks);
        }
        if z == cz {
            sink.put(x, floor + 13, z, Block::LANTERN.default_state);
        }
    }
    if x == cx && z == lot.rect.max_z - 1 && !lot.rect.on_edge(x, z) {
        sink.put(x, floor + 1, z, Block::LECTERN.default_state);
        sink.put(x, floor + 2, z, Block::CANDLE.default_state);
    }
}

fn place_town_church(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if palette.kind == PaletteKind::Sandstone {
        place_desert_church(sink, lot, x, floor, ground, z, palette);
        return;
    }
    place_gabled(sink, lot.rect, x, floor, ground, z, palette, 8, true);
    let pitch = roof_pitch(palette);
    let (roof_y, _) = gable_roof_y_pitch(lot.rect, x, z, floor + 8, 1, pitch);
    interior::furnish_chapel(sink, lot.rect, x, floor, z, roof_y, palette, true);
    let (cx, cz) = lot.rect.center();
    let tower = (x - cx).abs() <= 1 && (z - lot.rect.min_z).abs() <= 2;
    if tower {
        for y in floor + 8..=floor + 18 {
            sink.put(x, y, z, palette.bricks);
        }
        if x == cx && z == cz {
            sink.put(
                x,
                floor + 19,
                z,
                stair_state(palette.brick_stairs, Dir::South),
            );
            sink.put(x, floor + 20, z, Block::LANTERN.default_state);
        }
        if (x + z) % 2 == 0 {
            sink.put(x, floor + 12, z, Block::GLASS_PANE.default_state);
        }
    }
}

/// Taiga stave church: dark-oak stave walls, stepped gables, dragon-head peaks.
fn place_stave_church(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let along_x = r.width() >= r.depth();
    let (cx, cz) = r.center();
    let inner = if along_x {
        (x - cx).abs() <= r.width() / 4
    } else {
        (z - cz).abs() <= r.depth() / 4
    };
    let eaves = floor + 7 + if inner { 4 } else { 0 };
    let (roof_y, _) = gable_roof_y_pitch(r, x, z, eaves, 1, 2);
    let edge = r.on_edge(x, z);
    let stave = r.is_corner(x, z)
        || (along_x && (x - r.min_x) % 2 == 0)
        || (!along_x && (z - r.min_z) % 2 == 0);
    if edge {
        for y in floor..roof_y {
            sink.put(
                x,
                y,
                z,
                if stave {
                    Block::DARK_OAK_LOG.default_state
                } else {
                    palette.planks
                },
            );
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && (x + z) % 3 == 0 {
            sink.put(x, floor + 3, z, Block::GLASS_PANE.default_state);
            sink.put(x, floor + 4, z, Block::GLASS_PANE.default_state);
        }
    } else {
        sink.put(x, floor, z, palette.planks);
        clear_above(sink, x, floor + 1, roof_y - 1, z);
        interior::furnish_chapel(sink, r, x, floor, z, roof_y, palette, true);
    }
    place_roof_pitched(sink, r, x, eaves, z, palette, 1, 2);
    // Dragon heads on the outer gable peaks and the stepped inner gable.
    let on_ridge = if along_x {
        (z - cz).abs() == 0
    } else {
        (x - cx).abs() == 0
    };
    let along = if along_x { x - cx } else { z - cz };
    let span = if along_x { r.width() } else { r.depth() };
    let outer_end = if along_x {
        x == r.min_x || x == r.max_x
    } else {
        z == r.min_z || z == r.max_z
    };
    let inner_end = along.abs() == span / 4;
    if on_ridge && (outer_end || inner_end) {
        sink.put(x, roof_y + 1, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, roof_y + 2, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, roof_y + 3, z, Block::DRAGON_HEAD.default_state);
    }
    clear_hill_above_roof(sink, x, roof_y, ground, z, false);
}

fn place_desert_church(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let eaves = floor + 8;
    let edge = r.on_edge(x, z);
    if edge {
        for y in floor..=eaves {
            sink.put(x, y, z, palette.bricks);
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && (x + z) % 4 == 0 {
            sink.put(x, floor + 3, z, Block::GLASS_PANE.default_state);
            sink.put(x, floor + 4, z, Block::GLASS_PANE.default_state);
        }
        sink.put(x, eaves + 1, z, palette.brick_wall);
    } else {
        sink.put(x, floor, z, palette.path);
        clear_above(sink, x, floor + 1, eaves - 1, z);
        interior::furnish_chapel(sink, r, x, floor, z, eaves, palette, true);
    }
    place_flat_roof(sink, r, x, eaves, z, palette, BuildingKind::Church);
    clear_hill_above_roof(sink, x, eaves, ground, z, false);
}

fn place_windmill(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let (cx, cz) = lot.rect.center();
    let dx = x - cx;
    let dz = z - cz;
    let cheb = dx.abs().max(dz.abs());
    if cheb > 3 {
        return;
    }
    let taper = floor + 8;
    let cap = floor + 18;
    let mill_wall = |y: i32| {
        if y <= floor + 3 {
            palette.cobble
        } else {
            palette.planks
        }
    };
    if cheb == 3 {
        for y in floor..taper {
            sink.put(x, y, z, mill_wall(y));
        }
        if dx == 0 && dz == 3 {
            interior::place_door(sink, x, floor + 1, z, Dir::South, false);
        } else if (x + z) % 3 == 0 {
            sink.put(x, floor + 5, z, Block::GLASS_PANE.default_state);
        }
        place_mill_blades(sink, x, z, cx, cz, floor);
        return;
    }
    if cheb == 2 {
        clear_above(sink, x, floor + 1, taper - 1, z);
        sink.put(x, floor, z, palette.planks);
        for y in taper..cap {
            sink.put(x, y, z, mill_wall(y));
        }
        if (x + z) % 3 == 0 {
            sink.put(x, taper + 2, z, Block::GLASS_PANE.default_state);
        }
        interior::furnish_house(
            sink,
            BuildingKind::Windmill,
            lot.rect,
            x,
            floor,
            z,
            taper,
            1,
            palette,
        );
        seal_mill_cap(sink, x, cap, z, palette, false);
        return;
    }
    clear_above(sink, x, floor + 1, cap - 2, z);
    sink.put(x, floor, z, palette.planks);
    sink.put(x, floor + 6, z, palette.planks);
    sink.put(x, floor + 12, z, palette.planks);
    interior::furnish_house(
        sink,
        BuildingKind::Windmill,
        lot.rect,
        x,
        floor,
        z,
        cap - 1,
        2,
        palette,
    );
    seal_mill_cap(sink, x, cap, z, palette, dx == 0 && dz == 0);
    if dx == 0 && dz == 0 {
        place_mill_blades(sink, x, z, cx, cz, floor);
        seal_mill_cap(sink, x, cap, z, palette, true);
    }
}

fn seal_mill_cap(
    sink: &mut impl BlockSink,
    x: i32,
    cap: i32,
    z: i32,
    palette: &Palette,
    hub: bool,
) {
    // Full blocks, not slabs or sail trapdoors, so the interior cannot see sky.
    sink.put(x, cap - 1, z, palette.planks);
    sink.put(x, cap, z, palette.planks);
    if hub {
        sink.put(x, cap - 1, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, cap, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, cap + 1, z, Block::DARK_OAK_LOG.default_state);
    }
}

fn place_outpost(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let _ = plan;
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let top = floor + lot.kind.wall_h();
    let base = ground.min(floor);
    if r.on_edge(x, z) {
        for y in base..=top {
            sink.put(
                x,
                y,
                z,
                if y <= floor + 2 || r.is_corner(x, z) {
                    Block::DARK_OAK_LOG.default_state
                } else if y == floor + 4 || y == floor + 8 {
                    Block::COBBLESTONE.default_state
                } else {
                    Block::DARK_OAK_PLANKS.default_state
                },
            );
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), false);
        } else if !r.is_corner(x, z) && (x + z) % 2 == 0 {
            sink.put(x, floor + 5, z, Block::GLASS_PANE.default_state);
            sink.put(x, floor + 9, z, Block::GLASS_PANE.default_state);
        }
        sink.put(x, top + 1, z, Block::DARK_OAK_PLANKS.default_state);
        if r.is_corner(x, z) {
            sink.put(x, top + 2, z, Block::BLACK_BANNER.default_state);
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, Block::COBBLESTONE.default_state);
        sink.put(x, floor + 4, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, floor + 8, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, top, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, top + 1, z, Block::DARK_OAK_PLANKS.default_state);
        if x == r.center().0 && z == r.center().1 {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 5, z, Block::LADDER.default_state);
            sink.put(x, floor + 9, z, Block::LADDER.default_state);
            sink.put(x, top - 1, z, Block::LANTERN.default_state);
        } else if (x + z) % 4 == 0 {
            sink.put(x, floor + 1, z, Block::CHEST.default_state);
        }
    }
    let _ = palette;
}

fn is_cathedral_mass(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::CathedralNave
            | CellKind::CathedralTransept
            | CellKind::CathedralChoir
            | CellKind::CathedralTower
    )
}

fn gothic_shell_edge(plan: &TownPlan, x: i32, z: i32) -> bool {
    Dir::ALL
        .iter()
        .any(|dir| !is_cathedral_mass(plan.occ.kind(x + dir.dx(), z + dir.dz())))
}

fn gothic_stone(x: i32, y: i32, z: i32, floor: i32) -> &'static BlockState {
    if y <= floor + 1 {
        if (x + z) % 2 == 0 {
            Block::ANDESITE.default_state
        } else {
            Block::STONE_BRICKS.default_state
        }
    } else if (x + z + y) % 6 == 0 {
        Block::STONE_BRICKS.default_state
    } else if (x + z) % 5 == 0 {
        Block::SMOOTH_STONE.default_state
    } else {
        Block::CALCITE.default_state
    }
}

fn gothic_roof_y(rect: Rect, x: i32, z: i32, eaves_y: i32) -> (i32, Dir) {
    let along_x = rect.width() >= rect.depth();
    let ridge = if along_x {
        rect.min_z.midpoint(rect.max_z)
    } else {
        rect.min_x.midpoint(rect.max_x)
    };
    let dist = if along_x {
        (z - ridge).abs()
    } else {
        (x - ridge).abs()
    };
    let span = if along_x { rect.depth() } else { rect.width() };
    let half = span / 2;
    let roof_y = eaves_y + 1 + (half - dist).max(0) * 2;
    let roof_dir = if along_x {
        if z < ridge { Dir::North } else { Dir::South }
    } else if x < ridge {
        Dir::West
    } else {
        Dir::East
    };
    (roof_y, roof_dir)
}

fn place_church_mass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    kind: CellKind,
) {
    match plan.palette {
        PaletteKind::Sandstone => {
            place_basilica_mass(sink, plan, x, floor, ground, z, palette, kind);
        }
        PaletteKind::Spruce => {
            place_romanesque_mass(sink, plan, x, floor, ground, z, palette, kind);
        }
        PaletteKind::Oak | PaletteKind::Mangrove => {
            place_gothic_mass(sink, plan, x, floor, ground, z, palette, kind);
        }
    }
}

fn basilica_stone(x: i32, y: i32, z: i32, floor: i32, palette: &Palette) -> &'static BlockState {
    if y <= floor + 1 {
        palette.cobble
    } else if (x + z + y) % 5 == 0 {
        palette.bricks
    } else {
        palette.planks
    }
}

fn place_basilica_mass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    kind: CellKind,
) {
    let rect = blob_of(plan, x, z, kind);
    let floor = church_mass_floor(plan, x, z, rect);
    foundation(sink, x, floor, ground, z, palette);
    if !in_cathedral_city(plan, x, z) {
        widen_piling(sink, plan, x, floor, ground, z, palette);
    }
    if kind == CellKind::CathedralTower {
        place_basilica_minaret(sink, rect, x, floor, ground, z, palette);
        return;
    }
    let (_cx, cz) = rect.center();
    let edge = gothic_shell_edge(plan, x, z);
    let west_front = kind == CellKind::CathedralNave && x == rect.min_x;
    if kind == CellKind::CathedralChoir {
        place_gold_dome(sink, rect, x, floor, ground, z, palette, edge);
        return;
    }
    let eaves = if west_front { floor + 14 } else { floor + 10 };
    let (roof_y, roof_dir) = gothic_roof_y(rect, x, z, eaves);
    if edge {
        let base = ground.min(floor);
        for y in base..roof_y {
            sink.put(x, y, z, basilica_stone(x, y, z, floor, palette));
        }
        if west_front && z == cz {
            interior::place_door(sink, x, floor + 1, z, Dir::West, true);
        }
        if !west_front && !rect.is_corner(x, z) && (x + z) % 3 == 0 {
            for y in floor + 3..=floor + 7 {
                sink.put(
                    x,
                    y,
                    z,
                    if y % 2 == 0 {
                        Block::ORANGE_STAINED_GLASS_PANE.default_state
                    } else {
                        Block::YELLOW_STAINED_GLASS_PANE.default_state
                    },
                );
            }
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 2, z);
        sink.put(x, floor, z, palette.bricks);
        sink.put(x, roof_y - 1, z, palette.planks);
        interior::furnish_cathedral(sink, rect, kind, x, floor, z, roof_y, palette);
    }
    if dist_to_ridge(rect, x, z) == 0 {
        sink.put(x, roof_y, z, palette.planks);
    } else if palette.kind.is_desert() {
        sink.put(x, roof_y, z, roof_cap_block(palette));
        sink.put(x, roof_y - 1, z, roof_cap_block(palette));
        let _ = roof_dir;
    } else {
        sink.put(x, roof_y, z, stair_state(palette.roof, roof_dir));
    }
    if west_front {
        sink.put(x, roof_y + 1, z, palette.brick_wall);
    }
    clear_hill_above_roof(sink, x, roof_y, ground, z, false);
}

fn place_gold_dome(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    _edge: bool,
) {
    let (cx, cz) = rect.center();
    let dx = x - cx;
    let dz = z - cz;
    let dist2 = dx * dx + dz * dz;
    // 15-wide hemisphere (radius 7) over the crossing.
    let r = (rect.width().min(rect.depth()) / 2).clamp(6, 7);
    let r2 = r * r;
    let drum = floor + 10;
    let base = ground.min(floor);
    if dist2 > r2 {
        for y in base..=drum {
            sink.put(x, y, z, basilica_stone(x, y, z, floor, palette));
        }
        sink.put(x, drum + 1, z, Block::ORANGE_TERRACOTTA.default_state);
        clear_hill_above_roof(sink, x, drum + 1, ground, z, false);
        return;
    }
    let wall = dist2 >= (r - 1) * (r - 1);
    if wall {
        for y in base..=drum {
            sink.put(x, y, z, basilica_stone(x, y, z, floor, palette));
        }
        if (x + z) % 2 == 0 {
            sink.put(
                x,
                floor + 5,
                z,
                Block::ORANGE_STAINED_GLASS_PANE.default_state,
            );
            sink.put(
                x,
                floor + 6,
                z,
                Block::YELLOW_STAINED_GLASS_PANE.default_state,
            );
            sink.put(
                x,
                floor + 7,
                z,
                Block::ORANGE_STAINED_GLASS_PANE.default_state,
            );
        }
    } else {
        clear_above(sink, x, floor + 1, drum - 1, z);
        sink.put(x, floor, z, palette.bricks);
        interior::furnish_cathedral(
            sink,
            rect,
            CellKind::CathedralChoir,
            x,
            floor,
            z,
            drum,
            palette,
        );
    }
    // Hemisphere shell: each column's height is sqrt(R^2 - d^2).
    let h = (r2 - dist2).max(0).isqrt();
    let dome_y = drum + h;
    let gold = h >= r - 2 || dist2 <= 2;
    let cap = if gold {
        Block::GOLD_BLOCK.default_state
    } else if h <= 1 {
        Block::ORANGE_TERRACOTTA.default_state
    } else {
        Block::YELLOW_TERRACOTTA.default_state
    };
    sink.put(x, dome_y, z, cap);
    if h > 0 {
        sink.put(x, dome_y - 1, z, cap);
    }
    if dx == 0 && dz == 0 {
        sink.put(x, dome_y + 1, z, Block::GOLD_BLOCK.default_state);
        sink.put(x, dome_y + 2, z, palette.brick_wall);
        sink.put(x, dome_y + 3, z, Block::LANTERN.default_state);
    }
    clear_hill_above_roof(sink, x, dome_y + 1, ground, z, false);
}

fn place_basilica_minaret(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let (cx, cz) = rect.center();
    let cheb = (x - cx).abs().max((z - cz).abs());
    let manh = (x - cx).abs() + (z - cz).abs();
    let gallery = floor + 28;
    let lantern = gallery + 3;
    let cap = lantern + 2;
    let in_shaft = cheb <= 2 && manh <= 3;
    let edge = cheb == 2 || cheb == 3 || (cheb == 1 && manh == 3);
    let balcony = cheb == 4 && manh <= 7;
    let base = ground.min(floor);
    if balcony {
        let post = manh == 4;
        if post {
            for y in base..=gallery {
                sink.put(x, y, z, basilica_stone(x, y, z, floor, palette));
            }
        } else {
            for y in base..=floor {
                sink.put(x, y, z, palette.bricks);
            }
        }
        sink.put(x, gallery, z, Block::CUT_SANDSTONE.default_state);
        sink.put(x, gallery + 1, z, Block::SANDSTONE_SLAB.default_state);
        sink.put(x, gallery + 2, z, palette.brick_wall);
        clear_hill_above_roof(sink, x, gallery + 2, ground, z, false);
        return;
    }
    if !in_shaft && !edge {
        for y in base..=floor {
            sink.put(x, y, z, palette.bricks);
        }
        sink.put(x, floor + 1, z, palette.planks);
        return;
    }
    if edge {
        for y in base..=gallery {
            sink.put(x, y, z, basilica_stone(x, y, z, floor, palette));
        }
        sink.put(x, gallery + 1, z, palette.brick_wall);
        if (x + z) % 2 == 0 {
            sink.put(
                x,
                floor + 10,
                z,
                Block::ORANGE_STAINED_GLASS_PANE.default_state,
            );
            sink.put(
                x,
                floor + 18,
                z,
                Block::YELLOW_STAINED_GLASS_PANE.default_state,
            );
        }
    } else {
        clear_above(sink, x, floor + 1, lantern - 1, z);
        sink.put(x, floor, z, palette.bricks);
        for storey in [8, 16, 24] {
            sink.put(x, floor + storey, z, palette.planks);
        }
        if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 9, z, Block::LADDER.default_state);
            sink.put(x, floor + 17, z, Block::LADDER.default_state);
            sink.put(x, floor + 25, z, Block::LADDER.default_state);
        }
    }
    for y in gallery + 1..=cap {
        if cheb <= 1 {
            sink.put(
                x,
                y,
                z,
                if y >= lantern {
                    Block::GOLD_BLOCK.default_state
                } else {
                    palette.bricks
                },
            );
        }
    }
    if cheb == 0 {
        sink.put(x, cap + 1, z, Block::GOLD_BLOCK.default_state);
        sink.put(x, cap + 2, z, Block::LANTERN.default_state);
    }
    clear_hill_above_roof(sink, x, cap + 1, ground, z, false);
}

fn romanesque_stone(x: i32, y: i32, z: i32, floor: i32, palette: &Palette) -> &'static BlockState {
    if y <= floor + 1 {
        palette.cobble
    } else if (x + z) % 3 == 0 {
        palette.log
    } else if (x + z + y) % 5 == 0 {
        palette.mossy_bricks
    } else {
        palette.bricks
    }
}

fn place_romanesque_mass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    kind: CellKind,
) {
    let rect = blob_of(plan, x, z, kind);
    let floor = church_mass_floor(plan, x, z, rect);
    foundation(sink, x, floor, ground, z, palette);
    if !in_cathedral_city(plan, x, z) {
        widen_piling(sink, plan, x, floor, ground, z, palette);
    }
    if kind == CellKind::CathedralTower {
        place_romanesque_tower(sink, rect, x, floor, ground, z, palette);
        return;
    }
    let (_cx, cz) = rect.center();
    let edge = gothic_shell_edge(plan, x, z);
    let west_front = kind == CellKind::CathedralNave && x == rect.min_x;
    let eaves = if west_front { floor + 14 } else { floor + 11 };
    let (roof_y, roof_dir) = romanesque_roof_y(rect, x, z, eaves);
    if edge {
        let base = ground.min(floor);
        for y in base..roof_y {
            sink.put(x, y, z, romanesque_stone(x, y, z, floor, palette));
        }
        if west_front && z == cz {
            interior::place_door(sink, x, floor + 1, z, Dir::West, true);
        }
        if !west_front && !rect.is_corner(x, z) && (x + z) % 3 == 0 {
            sink.put(x, floor + 4, z, Block::GLASS_PANE.default_state);
            sink.put(x, floor + 5, z, Block::GLASS_PANE.default_state);
            sink.put(
                x,
                floor + 6,
                z,
                stair_state(&Block::STONE_BRICK_STAIRS, Dir::South),
            );
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 2, z);
        sink.put(x, floor, z, palette.planks);
        sink.put(x, roof_y - 1, z, palette.planks);
        interior::furnish_cathedral(sink, rect, kind, x, floor, z, roof_y, palette);
    }
    if dist_to_ridge(rect, x, z) == 0 {
        sink.put(x, roof_y, z, palette.planks);
        sink.put(x, roof_y + 1, z, palette.slab);
    } else {
        sink.put(x, roof_y, z, stair_state(palette.roof, roof_dir));
    }
    clear_hill_above_roof(sink, x, roof_y + 1, ground, z, false);
}

fn romanesque_roof_y(rect: Rect, x: i32, z: i32, eaves_y: i32) -> (i32, Dir) {
    let along_x = rect.width() >= rect.depth();
    let ridge = if along_x {
        rect.min_z.midpoint(rect.max_z)
    } else {
        rect.min_x.midpoint(rect.max_x)
    };
    let dist = if along_x {
        (z - ridge).abs()
    } else {
        (x - ridge).abs()
    };
    let span = if along_x { rect.depth() } else { rect.width() };
    let half = span / 2;
    let roof_y = eaves_y + 1 + (half - dist).max(0) * 3;
    let roof_dir = if along_x {
        if z < ridge { Dir::North } else { Dir::South }
    } else if x < ridge {
        Dir::West
    } else {
        Dir::East
    };
    (roof_y, roof_dir)
}

fn place_romanesque_tower(
    sink: &mut impl BlockSink,
    rect: Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let (cx, cz) = rect.center();
    let cheb = (x - cx).abs().max((z - cz).abs());
    let manh = (x - cx).abs() + (z - cz).abs();
    let in_round = cheb <= 2 && manh <= 3;
    let edge = cheb == 2 || (cheb == 1 && manh == 3);
    let top = floor + 18;
    let base = ground.min(floor);
    if !in_round {
        let base = ground.min(floor);
        for y in base..=floor {
            sink.put(x, y, z, palette.bricks);
        }
        sink.put(x, floor + 1, z, palette.planks);
        return;
    }
    if edge {
        for y in base..=top {
            sink.put(x, y, z, romanesque_stone(x, y, z, floor, palette));
        }
        if (x + z) % 2 == 0 {
            sink.put(x, floor + 8, z, Block::GLASS_PANE.default_state);
            sink.put(x, floor + 9, z, Block::GLASS_PANE.default_state);
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, palette.planks);
        sink.put(x, floor + 8, z, palette.planks);
        sink.put(x, top, z, palette.bricks);
        if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 9, z, Block::LADDER.default_state);
            sink.put(x, top - 1, z, Block::LANTERN.default_state);
        }
    }
    let cone = top + 1 + (2 - cheb).max(0) * 3;
    for y in top + 1..=cone {
        sink.put(
            x,
            y,
            z,
            if y == cone {
                stair_state(palette.roof, Dir::South)
            } else {
                palette.planks
            },
        );
    }
    clear_hill_above_roof(sink, x, cone, ground, z, false);
}

fn place_gothic_mass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    _floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
    kind: CellKind,
) {
    let rect = blob_of(plan, x, z, kind);
    let floor = church_mass_floor(plan, x, z, rect);
    foundation(sink, x, floor, ground, z, palette);
    if !in_cathedral_city(plan, x, z) {
        widen_piling(sink, plan, x, floor, ground, z, palette);
    }
    if kind == CellKind::CathedralTower {
        place_gothic_tower(sink, plan, rect, x, floor, ground, z, palette);
        return;
    }
    let west_front = kind == CellKind::CathedralNave && x == rect.min_x;
    let rose_col = west_front && (z - rect.center().1).abs() <= 7;
    let rose_top = floor + 20;
    // Gable sits above the 13-wide wheel so deepslate bands cannot cross it.
    let eaves = if west_front { floor + 22 } else { floor + 16 };
    let (roof_y, roof_dir) = gothic_roof_y(rect, x, z, eaves);
    let edge = gothic_shell_edge(plan, x, z);
    let (cx, cz) = rect.center();
    if edge {
        let base = ground.min(floor);
        for y in base..roof_y {
            let dy = y - (floor + 13);
            let dz = z - cz;
            if rose_col && dy * dy + dz * dz <= 49 {
                continue;
            }
            sink.put(x, y, z, gothic_stone(x, y, z, floor));
        }
        if west_front && z == cz {
            interior::place_door(sink, x, floor + 1, z, Dir::West, true);
        }
        if !west_front && !rect.is_corner(x, z) && (x + z) % 3 == 0 {
            for y in floor + 4..=floor + 10 {
                let pane = if y % 2 == 0 {
                    Block::PURPLE_STAINED_GLASS_PANE.default_state
                } else {
                    Block::YELLOW_STAINED_GLASS_PANE.default_state
                };
                sink.put(x, y, z, pane);
            }
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 2, z);
        sink.put(x, floor, z, Block::SMOOTH_STONE.default_state);
        sink.put(x, roof_y - 1, z, Block::CALCITE.default_state);
        if (x - cx).abs() == 2 && (x - rect.min_x) % 5 == 2 && kind == CellKind::CathedralNave {
            for y in floor + 1..=floor + 12 {
                sink.put(x, y, z, Block::CALCITE.default_state);
            }
        }
        interior::furnish_cathedral(sink, rect, kind, x, floor, z, roof_y, palette);
    }
    if west_front {
        if roof_y > rose_top {
            sink.put(x, roof_y, z, Block::CALCITE.default_state);
        }
    } else if dist_to_ridge(rect, x, z) == 0 {
        sink.put(x, roof_y, z, Block::DEEPSLATE_TILES.default_state);
    } else {
        sink.put(
            x,
            roof_y,
            z,
            stair_state(&Block::DEEPSLATE_TILE_STAIRS, roof_dir),
        );
    }
    if rose_col {
        place_rose_window(sink, x, floor, z, cz);
    }
    clear_hill_above_roof(sink, x, roof_y, ground, z, false);
}

fn dist_to_ridge(rect: Rect, x: i32, z: i32) -> i32 {
    let along_x = rect.width() >= rect.depth();
    let ridge = if along_x {
        rect.min_z.midpoint(rect.max_z)
    } else {
        rect.min_x.midpoint(rect.max_x)
    };
    if along_x {
        (z - ridge).abs()
    } else {
        (x - ridge).abs()
    }
}

fn place_gothic_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    rect: Rect,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let extra = ((plan.seed % 3) as i32) * 4;
    let top = floor + 32 + extra;
    let (cx, cz) = rect.center();
    let cheb = (x - cx).abs().max((z - cz).abs());
    let edge = gothic_shell_edge(plan, x, z) || rect.on_edge(x, z);
    let base = ground.min(floor);
    if edge {
        for y in base..=top {
            sink.put(x, y, z, gothic_stone(x, y, z, floor));
        }
        if !rect.is_corner(x, z) && (x + z) % 2 == 0 {
            sink.put(
                x,
                floor + 8,
                z,
                Block::PURPLE_STAINED_GLASS_PANE.default_state,
            );
            sink.put(
                x,
                floor + 9,
                z,
                Block::PURPLE_STAINED_GLASS_PANE.default_state,
            );
            sink.put(
                x,
                floor + 16,
                z,
                Block::PURPLE_STAINED_GLASS_PANE.default_state,
            );
            sink.put(
                x,
                floor + 24,
                z,
                Block::PURPLE_STAINED_GLASS_PANE.default_state,
            );
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, Block::SMOOTH_STONE.default_state);
        sink.put(x, floor + 8, z, palette.planks);
        sink.put(x, floor + 16, z, palette.planks);
        sink.put(x, floor + 24, z, palette.planks);
        sink.put(x, top, z, Block::STONE_BRICKS.default_state);
        if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 9, z, Block::LADDER.default_state);
            sink.put(x, floor + 17, z, Block::LADDER.default_state);
            sink.put(x, floor + 25, z, Block::LADDER.default_state);
            sink.put(x, top - 1, z, Block::LANTERN.default_state);
        }
    }
    let spire_top = top + 1 + (3 - cheb).max(0) * 5;
    for y in top + 1..=spire_top {
        if y == spire_top {
            sink.put(
                x,
                y,
                z,
                stair_state(&Block::DEEPSLATE_TILE_STAIRS, Dir::South),
            );
        } else {
            sink.put(x, y, z, Block::STONE_BRICKS.default_state);
        }
    }
    clear_hill_above_roof(sink, x, spire_top, ground, z, false);
}

fn place_flying_buttress(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let mut mass_floor = floor;
    for dir in Dir::ALL {
        let nx = x + dir.dx();
        let nz = z + dir.dz();
        let kind = plan.occ.kind(nx, nz);
        if is_cathedral_mass(kind) {
            mass_floor = church_mass_floor(plan, nx, nz, blob_of(plan, nx, nz, kind));
            break;
        }
    }
    foundation(sink, x, mass_floor, ground, z, palette);
    let dist = dist_to_cathedral_mass(plan, x, z);
    let against_mass = dist <= 2;
    let base = ground.min(mass_floor);
    if against_mass {
        sink.put(x, mass_floor, z, Block::ANDESITE.default_state);
        for y in [mass_floor + 8, mass_floor + 12, mass_floor + 16] {
            sink.put(x, y, z, stair_state(&Block::STONE_BRICK_STAIRS, Dir::South));
        }
        sink.put(x, mass_floor + 10, z, Block::STONE_BRICK_SLAB.default_state);
        clear_above(sink, x, mass_floor + 1, mass_floor + 7, z);
    } else {
        for y in base..=mass_floor + 18 {
            sink.put(
                x,
                y,
                z,
                if y <= mass_floor + 2 {
                    Block::ANDESITE.default_state
                } else if (x + z + y) % 3 == 0 {
                    Block::STONE_BRICKS.default_state
                } else {
                    Block::CALCITE.default_state
                },
            );
        }
        sink.put(x, mass_floor + 19, z, palette.brick_wall);
        sink.put(
            x,
            mass_floor + 20,
            z,
            stair_state(&Block::DEEPSLATE_TILE_STAIRS, Dir::South),
        );
    }
}

fn dist_to_cathedral_mass(plan: &TownPlan, x: i32, z: i32) -> i32 {
    let mut best = 8;
    for dz in -4..=4 {
        for dx in -4..=4 {
            if is_cathedral_mass(plan.occ.kind(x + dx, z + dz)) {
                best = best.min(dx.abs().max(dz.abs()));
            }
        }
    }
    best
}

fn place_cathedral(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    place_gabled(sink, lot.rect, x, floor, ground, z, palette, 16, true);
    let (roof_y, _) = gable_roof_y(lot.rect, x, z, floor + 16, 1);
    interior::furnish_chapel(sink, lot.rect, x, floor, z, roof_y, palette, true);
}

fn place_bell_tower(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let top = floor + lot.kind.wall_h();
    if r.on_edge(x, z) {
        for y in floor..=top {
            sink.put(x, y, z, palette.bricks);
        }
        if interior::gable_door_at(r, x, z) {
            interior::place_door(sink, x, floor + 1, z, interior::outward(r, x, z), true);
        } else if !r.is_corner(x, z) && y_open_belfry(x, z) {
            sink.put(x, top - 3, z, Block::IRON_BARS.default_state);
            sink.put(x, top - 2, z, Block::IRON_BARS.default_state);
            sink.put(x, floor + 6, z, Block::GLASS_PANE.default_state);
        }
        if ((x + z) & 1) == 0 {
            sink.put(x, top + 1, z, palette.bricks);
            sink.put(x, top + 2, z, palette.brick_wall);
        }
        if r.is_corner(x, z) {
            sink.put(x, top + 3, z, Block::LANTERN.default_state);
        }
    } else {
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, floor, z, palette.planks);
        sink.put(x, floor + 6, z, palette.planks);
        sink.put(x, floor + 12, z, palette.planks);
        sink.put(x, top, z, palette.path);
        if x == r.center().0 && z == r.center().1 {
            sink.put(x, floor + 1, z, Block::LADDER.default_state);
            sink.put(x, floor + 7, z, Block::LADDER.default_state);
            sink.put(x, floor + 13, z, Block::LADDER.default_state);
            sink.put(x, top + 1, z, Block::LANTERN.default_state);
        }
    }
}

fn y_open_belfry(x: i32, z: i32) -> bool {
    (x + z) % 2 == 0
}

fn near_extractive(plan: &TownPlan, x: i32, z: i32) -> bool {
    if plan.strips_trees(x, z) {
        return true;
    }
    for dz in -2..=2 {
        for dx in -2..=2 {
            if matches!(
                plan.occ.kind(x + dx, z + dz),
                CellKind::MineHead
                    | CellKind::MineRail
                    | CellKind::MineSpoil
                    | CellKind::MineAdit
                    | CellKind::Ruin
                    | CellKind::TourneyList
                    | CellKind::TourneyStand
                    | CellKind::Burnt
                    | CellKind::Dock
                    | CellKind::Ship
                    | CellKind::Boat
                    | CellKind::Quay
                    | CellKind::Crane
                    | CellKind::Breakwater
                    | CellKind::SiegeTrench
                    | CellKind::CityDitch
                    | CellKind::WaterWheel
                    | CellKind::MillRace
                    | CellKind::Sluice
                    | CellKind::Retaining
                    | CellKind::Vine
                    | CellKind::Lighthouse
                    | CellKind::Beacon
                    | CellKind::Ford
                    | CellKind::Weir
                    | CellKind::CutStone
                    | CellKind::HerbGarden
                    | CellKind::Maypole
                    | CellKind::MarketCross
                    | CellKind::Pillory
                    | CellKind::Ropewalk
                    | CellKind::Slipway
                    | CellKind::Sawpit
            ) {
                return true;
            }
        }
    }
    false
}

fn shipyard_bench_y(plan: &TownPlan, x: i32, z: i32) -> i32 {
    let sea = plan.heights.sea_level;
    let bx = x.div_euclid(4) * 4;
    let bz = z.div_euclid(4) * 4;
    let mut sum = 0;
    let mut n = 0;
    for zz in bz..bz + 4 {
        for xx in bx..bx + 4 {
            sum += plan.heights.height(xx, zz).max(sea);
            n += 1;
        }
    }
    let h = if n == 0 {
        plan.heights.height(x, z).max(sea)
    } else {
        sum / n
    };
    sea + ((h - sea).max(0) / 3) * 3
}

fn place_shipyard_yard(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.heights.sea_level;
    let y = shipyard_bench_y(plan, x, z).max(sea);
    let lo = ground.min(y).max(sink.floor_min() + 2);
    for yy in lo..=y {
        sink.put(
            x,
            yy,
            z,
            if yy == y {
                palette.grass
            } else {
                Block::DIRT.default_state
            },
        );
    }
    clear_above(sink, x, y + 1, y + 12, z);
    for dir in Dir::ALL {
        let ny = shipyard_bench_y(plan, x + dir.dx(), z + dir.dz());
        if ny < y {
            sink.put(x, y, z, palette.bricks);
            if ny <= y - 3 {
                sink.put(x, y + 1, z, palette.brick_wall);
            }
            break;
        }
    }
    let mix = (x.wrapping_mul(19) + z.wrapping_mul(11) + plan.seed as i32).unsigned_abs();
    match mix % 11 {
        0 => {
            sink.put(x, y + 1, z, palette.log);
            sink.put(x, y + 2, z, palette.log);
        }
        1 => sink.put(x, y + 1, z, Block::BARREL.default_state),
        2 => {
            sink.put(x, y + 1, z, palette.fence);
            sink.put(x, y + 2, z, Block::COBWEB.default_state);
        }
        _ => {}
    }
}

fn place_green(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.has_scene(x, z, crate::scenes::SceneKind::Shipyard) {
        place_shipyard_yard(sink, plan, x, ground, z, palette);
        return;
    }
    if plan.has_scene(x, z, crate::scenes::SceneKind::RoadsideInn) {
        place_inn_yard(sink, plan, x, ground, z, palette);
        return;
    }
    if plan.has_scene(x, z, crate::scenes::SceneKind::MountainFortress) {
        place_fortress_court(sink, plan, x, ground, z, palette);
        return;
    }
    // Sit on the snapped dirt. All-block clear_above cut hillsides when snap
    // stopped inside the hill; only air plants and leftover eaves here.
    strip_open_ground_clutter(sink, x, ground + 1, ground + 8, z);
    if !solid_terrain_above(sink, x, ground, z) {
        sink.put(x, ground, z, palette.grass);
        terrace_edge(sink, plan, x, ground, z, palette);
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::LumberCamp)
    {
        place_lumber_yard(sink, x, ground, z, palette);
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::CharcoalCamp)
    {
        place_charcoal_yard(sink, plan, x, ground, z, palette);
        return;
    }
    if plan.scene_at(x, z).is_some_and(|scene| {
        matches!(
            scene.kind,
            crate::scenes::SceneKind::BanditHideout | crate::scenes::SceneKind::BanditWarCamp
        )
    }) {
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::RuinedAbbey)
    {
        place_abbey_floor(sink, x, ground, z, palette);
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::CastleRuin)
    {
        place_castle_ruin_yard(sink, x, ground, z, palette);
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::RuinedCastle)
    {
        place_ruined_castle_yard(sink, plan, x, ground, z, palette);
        return;
    }
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::PillagerStronghold)
    {
        let mix = scatter_mix(x, z, plan.seed);
        sink.put(
            x,
            ground,
            z,
            if mix % 5 == 0 {
                palette.path
            } else {
                palette.grass
            },
        );
        clear_above(sink, x, ground + 1, ground + 6, z);
        if mix % 89 == 0 {
            sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
        } else if mix % 107 == 0 {
            sink.put(x, ground + 1, z, Block::CHEST.default_state);
        }
        return;
    }
    if near_extractive(plan, x, z) || in_mill_disc(plan, x, z) {
        return;
    }
    let mix = (x.wrapping_mul(17) + z.wrapping_mul(31) + plan.seed as i32).unsigned_abs();
    if palette.kind == PaletteKind::Sandstone {
        place_palm_column(sink, plan, x, ground, z);
        return;
    }
    match mix % 37 {
        0 => {
            sink.put(x, ground + 1, z, palette.log);
            sink.put(x, ground + 2, z, palette.log);
            sink.put(x, ground + 3, z, palette.leaves);
            sink.put(x, ground + 4, z, palette.leaves);
        }
        1 | 2 => sink.put(x, ground + 1, z, Block::SHORT_GRASS.default_state),
        3 => sink.put(x, ground + 1, z, Block::POPPY.default_state),
        4 => sink.put(x, ground + 1, z, Block::DANDELION.default_state),
        5 if plan.castle.inner.contains(x, z) => {
            sink.put(x, ground + 1, z, palette.cobble);
            sink.put(x, ground, z, MARKER_FLOOR.default_state);
        }
        _ => {}
    }
    if palette.kind == PaletteKind::Spruce && mix % 5 == 0 {
        sink.put(x, ground + 1, z, Block::SNOW.default_state);
    }
}

fn place_lumber_yard(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    let mix = (x.wrapping_mul(13) + z.wrapping_mul(7)).unsigned_abs();
    match mix % 11 {
        0 | 1 => {
            sink.put(x, ground + 1, z, palette.log);
            sink.put(x, ground + 2, z, palette.log);
            if mix % 2 == 0 {
                sink.put(x, ground + 3, z, palette.log);
            }
        }
        2 => sink.put(x, ground + 1, z, Block::CRAFTING_TABLE.default_state),
        3 => sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state),
        _ => {}
    }
}

fn place_charcoal_yard(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, Block::COARSE_DIRT.default_state);
    clear_above(sink, x, ground + 1, ground + 8, z);
    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|s| s.kind == crate::scenes::SceneKind::CharcoalCamp && s.rect.contains(x, z))
    {
        let clamps = [
            (scene.rect.min_x + 10, scene.rect.min_z + 11),
            (scene.rect.max_x - 7, scene.rect.min_z + 13),
            (scene.rect.min_x + 16, scene.rect.max_z - 6),
        ];
        let mut nearest = 8;
        for (cx, cz) in clamps {
            nearest = nearest.min((x - cx).abs().max((z - cz).abs()));
        }
        if nearest == 0 {
            sink.put(x, ground + 1, z, palette.log);
            sink.put(x, ground + 2, z, palette.log);
            sink.put(x, ground + 3, z, Block::CAMPFIRE.default_state);
            return;
        }
        if nearest == 1 {
            sink.put(x, ground + 1, z, Block::DIRT.default_state);
            sink.put(x, ground + 2, z, Block::DIRT.default_state);
            sink.put(x, ground + 3, z, Block::GRASS_BLOCK.default_state);
            return;
        }
        if nearest == 2 {
            sink.put(x, ground + 1, z, Block::COARSE_DIRT.default_state);
            return;
        }
    }
    let mix = (x.wrapping_mul(11) + z.wrapping_mul(19)).unsigned_abs();
    match mix % 9 {
        0 => {
            sink.put(x, ground + 1, z, palette.log);
            sink.put(x, ground + 2, z, palette.log);
            sink.put(x, ground + 3, z, palette.log);
        }
        1 => {
            sink.put(x, ground + 1, z, palette.log);
            sink.put(x, ground + 2, z, palette.log);
        }
        2 => sink.put(x, ground + 1, z, Block::BARREL.default_state),
        3 => {
            sink.put(x, ground + 1, z, palette.log);
            sink.put(x, ground + 2, z, palette.log);
        }
        4 => sink.put(x, ground + 1, z, palette.fence),
        _ => {}
    }
}

fn inn_well_center(plan: &TownPlan, x: i32, z: i32) -> Option<(i32, i32)> {
    let scene = plan.scene_at(x, z)?;
    if scene.kind != crate::scenes::SceneKind::RoadsideInn {
        return None;
    }
    for wz in scene.rect.min_z..=scene.rect.max_z {
        for wx in scene.rect.min_x..=scene.rect.max_x {
            if plan.occ.kind(wx, wz) == CellKind::Well {
                return Some(blob_of(plan, wx, wz, CellKind::Well).center());
            }
        }
    }
    None
}

fn place_inn_yard(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let mix = (x.wrapping_mul(3) + z).unsigned_abs() % 5;
    sink.put(
        x,
        ground,
        z,
        if mix <= 1 {
            palette.cobble
        } else {
            palette.gravel
        },
    );
    terrace_edge(sink, plan, x, ground, z, palette);
    clear_above(sink, x, ground + 1, ground + 4, z);
    let against_house = Dir::ALL.iter().any(|dir| {
        matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::Building | CellKind::Eave
        )
    });
    let tavern_sign = plan.lots.iter().any(|lot| {
        lot.kind == BuildingKind::Tavern
            && plan
                .scene_at(lot.rect.center().0, lot.rect.center().1)
                .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::RoadsideInn)
            && z == lot.rect.max_z + 1
            && x >= lot.rect.min_x + 2
            && x <= lot.rect.max_x - 2
            && !matches!(plan.occ.kind(x, z), CellKind::Well | CellKind::Wagon)
    });
    if tavern_sign {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
        sink.put(x, ground + 3, z, Block::OAK_HANGING_SIGN.default_state);
        return;
    }
    if let Some(barn) = plan.lots.iter().find(|lot| {
        lot.kind == BuildingKind::Barn
            && plan
                .scene_at(lot.rect.center().0, lot.rect.center().1)
                .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::RoadsideInn)
    }) {
        // Short hitching rail on the cobble in front of the stable eaves.
        let front = z == barn.rect.min_z - 1 || z == barn.rect.min_z - 2;
        if front && x >= barn.rect.min_x + 2 && x <= barn.rect.min_x + 7 {
            if x == barn.rect.min_x + 7 {
                sink.put(x, ground + 1, z, Block::CAULDRON.default_state);
            } else {
                sink.put(x, ground + 1, z, palette.fence);
                sink.put(x, ground + 2, z, palette.fence);
            }
            return;
        }
    }
    if against_house {
        return;
    }
    if let Some((wx, wz)) = inn_well_center(plan, x, z)
        && matches!((x - wx, z - wz), (-4 | 4, 0) | (0, 4))
    {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
        sink.put(x, ground + 3, z, Block::LANTERN.default_state);
    }
}

fn palm_hash(x: i32, z: i32, seed: u64) -> u32 {
    (x.wrapping_mul(17) + z.wrapping_mul(31) + seed as i32).unsigned_abs()
}

fn is_palm_origin(x: i32, z: i32, seed: u64) -> bool {
    palm_hash(x, z, seed) % 29 == 0
}

fn place_palm_column(sink: &mut impl BlockSink, plan: &TownPlan, x: i32, ground: i32, z: i32) {
    // One column, grounded on this cell. A lean into a neighbour whose
    // ground differs by more than one block was a 3D-diagonal frond.
    if !is_palm_origin(x, z, plan.seed) {
        return;
    }
    for y in 1..=4 {
        sink.put(x, ground + y, z, Block::JUNGLE_LOG.default_state);
    }
    sink.put(x, ground + 5, z, Block::JUNGLE_LEAVES.default_state);
    sink.put(x, ground + 6, z, Block::JUNGLE_LEAVES.default_state);
}

fn put_front_sign(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    sign_y: i32,
    z: i32,
    palette: &Palette,
) {
    if plan.occ.kind(x, z) == CellKind::Building {
        return;
    }
    sink.put(x, sign_y, z, Block::OAK_HANGING_SIGN.default_state);
    sink.put(x, sign_y + 1, z, palette.fence);
}

pub(crate) fn nearest_eave_lot(plan: &TownPlan, x: i32, z: i32) -> Option<&Lot> {
    let mut best: Option<(i32, u16, &Lot)> = None;
    for lot in &plan.lots {
        if lot.rect.contains(x, z) {
            continue;
        }
        if !Dir::ALL
            .iter()
            .any(|dir| lot.rect.contains(x - dir.dx(), z - dir.dz()))
        {
            continue;
        }
        let (cx, cz) = lot.rect.center();
        let dist = (cx - x).abs() + (cz - z).abs();
        match best {
            Some((best_dist, best_id, _))
                if dist > best_dist || (dist == best_dist && lot.id >= best_id) => {}
            _ => best = Some((dist, lot.id, lot)),
        }
    }
    best.map(|(_, _, lot)| lot)
}

fn place_eave(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.grass);
    if let Some(lot) = nearest_eave_lot(plan, x, z) {
        if lot.wfc.is_some()
            || !lot.uses_overhang()
            || (lot.kind == BuildingKind::Blacksmith
                && plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold))
        {
            return;
        }
        // Overhang on the 1-block ring only, at the adjacent house column's
        // floor so a hillside eave cannot float a second roof or jetty.
        let (hx, hz) = Dir::ALL
            .iter()
            .find_map(|dir| {
                let nx = x - dir.dx();
                let nz = z - dir.dz();
                lot.rect.contains(nx, nz).then_some((nx, nz))
            })
            .unwrap_or((x, z));
        let lot_floor = lot_stamp_floor(plan, lot, hx, hz);
        let eaves = lot_floor
            + if lot.kind == BuildingKind::Watchtower
                && plan.has_scene(x, z, crate::scenes::SceneKind::PillagerStronghold)
            {
                crate::scenes::WAR_TOWER_H
            } else {
                lot.wall_h()
            };
        if palette.kind == PaletteKind::Sandstone {
            let arcade = (x + z) % 2 == 0;
            if arcade {
                for y in ground + 1..eaves {
                    sink.put(x, y, z, palette.bricks);
                }
            }
            let face = Dir::ALL
                .iter()
                .copied()
                .find(|dir| lot.rect.contains(x - dir.dx(), z - dir.dz()))
                .unwrap_or(Dir::South);
            sink.put(x, eaves, z, stair_state(palette.roof, face));
        } else if lot.kind == BuildingKind::Watchtower {
            // Battered plinth, stone corbels, then a timber hoarding that
            // oversails the wall-walk. Written on the eave ring so neighbour
            // columns are not overwritten later.
            let face = Dir::ALL
                .iter()
                .copied()
                .find(|dir| lot.rect.contains(x - dir.dx(), z - dir.dz()))
                .unwrap_or(Dir::South);
            for y in ground..=floor.max(ground) + 4 {
                sink.put(x, y, z, palette.cobble);
            }
            sink.put(
                x,
                floor.max(ground) + 3,
                z,
                stair_state(palette.cobble_stairs, face),
            );
            sink.put(x, eaves - 1, z, palette.masonry(2));
            sink.put(x, eaves, z, palette.log);
            if (x + z) % 2 == 0 {
                sink.put(x, eaves + 1, z, palette.planks);
            } else {
                sink.put(x, eaves + 1, z, Block::OAK_TRAPDOOR.default_state);
            }
            sink.put(x, eaves + 2, z, Block::OAK_FENCE.default_state);
            sink.put(x, eaves + 3, z, palette.slab);
            if lot.rect.is_corner(x - face.dx(), z - face.dz()) {
                sink.put(x, eaves + 4, z, Block::LANTERN.default_state);
            }
        } else if lot.kind == BuildingKind::Outpost
            && plan.has_scene(x, z, crate::scenes::SceneKind::RuinedCastle)
        {
            let top = floor.max(ground) + crate::scenes::RUINED_KEEP_H;
            sink.put(x, top, z, palette.masonry(2));
            sink.put(x, top + 1, z, palette.slab);
        } else {
            let squeezed = Dir::ALL.iter().any(|dir| {
                let nx = x + dir.dx();
                let nz = z + dir.dz();
                plan.occ.kind(nx, nz) == CellKind::Building && plan.occ.lot(nx, nz) != lot.id
            });
            // A jetty into a one-block alley reads as a timber wall standing
            // on its own beside the neighbour.
            if !squeezed
                && lot.stories() >= 2
                && (lot.kind.timber_frame()
                    || lot.kind == BuildingKind::TownHall
                    || lot.uses_overhang())
            {
                place_jetty(sink, lot, x, lot_floor, z, palette);
            }
            let face = Dir::ALL
                .iter()
                .copied()
                .find(|dir| lot.rect.contains(x - dir.dx(), z - dir.dz()))
                .unwrap_or(Dir::South);
            // 1-block stair overhang only. `place_lot_roof` on the gable-end
            // eave stamps a ridge cap at full roof height, which is the
            // detached roof piece above the house.
            sink.put(x, eaves - 1, z, stair_state(palette.stairs, face));
            sink.put(x, eaves, z, stair_state(palette.stairs, face));
            if lot.kind == BuildingKind::Barn
                && plan
                    .scene_at(x, z)
                    .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::RoadsideInn)
            {
                let along = (x + z).rem_euclid(3);
                if along == 0 {
                    sink.put(x, lot_floor + 1, z, Block::HAY_BLOCK.default_state);
                    sink.put(x, lot_floor + 2, z, Block::HAY_BLOCK.default_state);
                    let loft = plan
                        .heights
                        .mean(
                            lot.rect.min_x,
                            lot.rect.min_z,
                            lot.rect.max_x,
                            lot.rect.max_z,
                        )
                        .max(plan.heights.sea_level + 2)
                        + 4;
                    sink.put(x, loft, z, Block::HAY_BLOCK.default_state);
                } else if along == 1 {
                    sink.put(x, lot_floor + 1, z, palette.fence);
                    sink.put(x, lot_floor + 2, z, palette.fence);
                }
            }
            if lot.kind == BuildingKind::Tavern
                && z == lot.rect.max_z + 1
                && x >= lot.rect.min_x + 2
                && x <= lot.rect.max_x - 2
            {
                put_front_sign(sink, plan, x, lot_floor + 1, z, palette);
            }
        }
    }
}

fn place_jetty(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    floor: i32,
    z: i32,
    palette: &Palette,
) {
    let stories = lot.stories().min(3);
    for s in 1..stories {
        let y = floor + s * 4;
        sink.put(x, y, z, palette.log);
        sink.put(x, y + 1, z, palette.planks);
        let stud = match lot.facing {
            Dir::North | Dir::South => (x - lot.rect.min_x) % 3 == 0,
            Dir::East | Dir::West => (z - lot.rect.min_z) % 3 == 0,
        };
        sink.put(
            x,
            y + 2,
            z,
            if stud {
                palette.log
            } else if window_here(lot, x, z, y + 2 - floor) {
                Block::GLASS_PANE.default_state
            } else {
                palette.infill(((x + y) as u8) & 7)
            },
        );
        sink.put(x, y + 3, z, palette.planks);
    }
}

fn place_harbor(sink: &mut impl BlockSink, plan: &TownPlan, x: i32, ground: i32, z: i32, sea: i32) {
    let gorge = plan
        .scenes
        .iter()
        .any(|scene| scene.kind == crate::scenes::SceneKind::Gorge && scene.rect.contains(x, z));
    if gorge {
        let water_y = sea.min(ground).max(sink.floor_min() + 4);
        sink.put(x, water_y.saturating_sub(1), z, Block::DIRT.default_state);
        sink.put(x, water_y, z, Block::WATER.default_state);
        for y in water_y + 1..=ground.max(sea) + 4 {
            sink.put(x, y, z, Block::AIR.default_state);
        }
        return;
    }
    let water_top = sea.max(ground);
    sink.put(x, water_top - 1, z, Block::DIRT.default_state);
    sink.put(x, water_top, z, Block::WATER.default_state);
    if ground < sea {
        for y in ground + 1..=sea {
            sink.put(x, y, z, Block::WATER.default_state);
        }
    }
}

fn place_shipyard_pier(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let y = sea.max(ground);
    let bed = plan
        .heights
        .height(x, z)
        .min(ground)
        .max(sink.floor_min() + 2);
    for yy in bed..=y {
        sink.put(x, yy, z, if yy == y { palette.planks } else { palette.log });
    }
    clear_above(sink, x, y + 1, y + 6, z);
    let mix = (x.wrapping_mul(5) + z.wrapping_mul(9)).unsigned_abs() % 5;
    match mix {
        0 => sink.put(x, y + 1, z, Block::BARREL.default_state),
        1 => sink.put(x, y + 1, z, Block::CHEST.default_state),
        2 => {
            sink.put(x, y + 1, z, palette.fence);
            sink.put(x, y + 2, z, Block::COBWEB.default_state);
        }
        3 => sink.put(x, y + 1, z, Block::COMPOSTER.default_state),
        _ => {
            sink.put(x, y + 1, z, Block::BARREL.default_state);
            if (x + z) % 2 == 0 {
                sink.put(x, y + 2, z, palette.fence);
            }
        }
    }
}

fn place_dock(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, sea: i32, palette: &Palette) {
    let y = sea.max(ground);
    sink.put(x, y, z, palette.planks);
    if (x + z) % 4 == 0 {
        sink.put(x, y + 1, z, palette.fence);
        if (x + z) % 8 == 0 {
            sink.put(x, y + 2, z, Block::LANTERN.default_state);
        }
    } else if (x + z) % 7 == 0 {
        sink.put(x, y + 1, z, Block::CHEST.default_state);
    }
}

fn place_boardwalk(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let mut y = if column_is_wet(ground, sea) {
        sea.max(ground)
    } else {
        ground
    };
    y = y.clamp(ground - MAX_CUT, ground + MAX_CUT_FILL);
    if column_is_wet(ground, sea) {
        y = y.max(sea);
    }
    for dir in Dir::ALL {
        let nx = x + dir.dx();
        let nz = z + dir.dz();
        if !plan.heights.is_dry(nx, nz) {
            continue;
        }
        let nk = plan.occ.kind(nx, nz);
        if !nk.is_road_surface() || nk == CellKind::Boardwalk {
            continue;
        }
        let ny = plan.heights.height(nx, nz);
        if ny > y + 1 {
            y = (ny - 1).min(ground + MAX_CUT_FILL);
        }
    }
    let bed = ground
        .clamp(sea - MAX_CUT_FILL, sea)
        .max(sink.floor_min() + 2);
    if (x + z) % 3 == 0 {
        for yy in bed..y {
            sink.put(x, yy, z, palette.log);
        }
    }
    sink.put(x, y, z, palette.planks);
    clear_above(sink, x, y + 1, y + 3, z);
    if (x + z) % 4 == 0 {
        sink.put(x, y + 1, z, palette.fence);
        if (x + z) % 8 == 0 {
            sink.put(x, y + 2, z, Block::LANTERN.default_state);
        }
    } else if (x + z) % 11 == 0 {
        sink.put(x, y + 1, z, Block::BARREL.default_state);
    }
}

fn dredge_hull(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, sea: i32) {
    if ground >= sea {
        return;
    }
    let keel = sea - 3;
    sink.put(x, keel - 1, z, Block::DIRT.default_state);
    for y in keel..=sea {
        sink.put(x, y, z, Block::WATER.default_state);
    }
}

fn ship_on_slipway(plan: &TownPlan, x: i32, z: i32) -> bool {
    let rect = blob_of(plan, x, z, CellKind::Ship);
    for zz in rect.min_z.saturating_sub(1)..=rect.max_z + 1 {
        for xx in rect.min_x.saturating_sub(1)..=rect.max_x + 1 {
            if plan.occ.kind(xx, zz) == CellKind::Slipway {
                return true;
            }
        }
    }
    false
}

fn hull_outward(out: Dir, across: i32, beam: i32) -> Dir {
    let mid = (beam - 1) / 2;
    let plus = match out {
        Dir::North | Dir::South => Dir::East,
        Dir::East | Dir::West => Dir::South,
    };
    if across >= mid { plus } else { plus.opposite() }
}

fn place_slip_hull(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    rect: &Rect,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let slip = slip_span(plan, x, z);
    let out = slip_water_dir(plan, slip);
    let (along, length, across, beam) = match out {
        Dir::South => (z - rect.min_z, rect.depth(), x - rect.min_x, rect.width()),
        Dir::North => (rect.max_z - z, rect.depth(), x - rect.min_x, rect.width()),
        Dir::East => (x - rect.min_x, rect.width(), z - rect.min_z, rect.depth()),
        Dir::West => (rect.max_x - x, rect.width(), z - rect.min_z, rect.depth()),
    };
    let mid = (beam - 1) / 2;
    let from_keel = (across - mid).abs();
    let mid_h = mid.clamp(2, 3);
    let bow_taper = 6.min((length - 1).max(1) / 2).max(2);
    let hull_half = if along >= length.saturating_sub(2) {
        mid_h
    } else if along < bow_taper {
        (mid_h * along / bow_taper).clamp(0, mid_h)
    } else {
        mid_h
    };
    let deck = slip_deck_y(plan, &slip, x, z, ground, sea);
    let seaward = slip_deck_y(plan, &slip, x + out.dx(), z + out.dz(), ground, sea);
    let lo = ground.min(sea).min(deck).max(sink.floor_min() + 2);
    for yy in lo..deck {
        sink.put(x, yy, z, palette.bricks);
    }
    if from_keel > hull_half {
        sink.put(
            x,
            deck,
            z,
            if seaward < deck {
                stair_state(palette.brick_stairs, out)
            } else {
                palette.planks
            },
        );
        clear_above(sink, x, deck + 1, deck + 12, z);
        return;
    }
    sink.put(
        x,
        deck,
        z,
        if from_keel == 0 || along % 3 == 0 {
            palette.log
        } else {
            palette.planks
        },
    );
    clear_above(sink, x, deck + 1, deck + 12, z);
    let keel = Block::DARK_OAK_LOG.default_state;
    let rise = if along <= 2 {
        2 - along
    } else if along >= length - 2 {
        along - (length - 3)
    } else {
        0
    };
    let rail = from_keel == hull_half;
    let rib = along % 2 == 0;
    let transom = along >= length - 2;
    let open = across > mid && !transom;
    let face = hull_outward(out, across, beam);
    let stair = stair_state(&Block::SPRUCE_STAIRS, face);
    let plank = Block::SPRUCE_PLANKS.default_state;
    let slab = Block::SPRUCE_SLAB.default_state;
    if from_keel == 0 {
        sink.put(x, deck, z, palette.log);
        sink.put(x, deck + 1, z, keel);
        if along == 0 {
            for h in 2..=4 + rise {
                sink.put(x, deck + h, z, keel);
            }
        } else if along == length - 1 {
            for h in 2..=3 + rise {
                sink.put(x, deck + h, z, keel);
            }
        } else {
            sink.put(x, deck + 2, z, keel);
            if along == length / 2 {
                for h in 3..=9 {
                    sink.put(x, deck + h, z, Block::SPRUCE_LOG.default_state);
                }
            }
        }
        return;
    }
    if transom {
        sink.put(x, deck + 1, z, plank);
        sink.put(x, deck + 2, z, plank);
        if rise > 0 {
            sink.put(x, deck + 3, z, plank);
        }
        sink.put(x, deck + 3 + rise, z, Block::DARK_OAK_FENCE.default_state);
        return;
    }
    if open {
        if rib {
            let rib_h = 1 + (hull_half - from_keel).clamp(0, 2) + rise;
            for h in 1..=rib_h {
                sink.put(
                    x,
                    deck + h,
                    z,
                    if h == rib_h {
                        Block::DARK_OAK_FENCE.default_state
                    } else {
                        keel
                    },
                );
            }
        } else if rail {
            sink.put(x, deck + 1, z, Block::DARK_OAK_FENCE.default_state);
        }
        return;
    }
    if rail {
        sink.put(x, deck + 1, z, stair);
        sink.put(x, deck + 2 + rise, z, slab);
        sink.put(x, deck + 3 + rise, z, Block::DARK_OAK_FENCE.default_state);
    } else if from_keel + 1 == hull_half {
        sink.put(x, deck + 1, z, plank);
        sink.put(x, deck + 2, z, stair);
    } else {
        sink.put(x, deck + 1, z, plank);
        if rise > 0 {
            sink.put(x, deck + 2, z, slab);
        }
    }
}

fn hull_half_beam(along: i32, length: i32, mid: i32) -> i32 {
    let span = (length - 1).max(1);
    let bow_taper = 5.min(span / 2).max(2);
    let stern_taper = 3.min(span / 3).max(1);
    if along < bow_taper {
        return (mid * along / bow_taper).clamp(0, mid);
    }
    if along > span - stern_taper {
        let from_stern = span - along;
        return (mid * (from_stern + 1) / stern_taper).clamp(0, mid);
    }
    mid
}

fn sheer_rise(along: i32, length: i32) -> i32 {
    if along <= 4 {
        4 - along
    } else if along >= length - 4 {
        along - (length - 5)
    } else {
        0
    }
}

fn place_ship(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Ship);
    let sea = plan.heights.sea_level;
    let slip = ship_on_slipway(plan, x, z);
    if slip {
        place_slip_hull(sink, plan, &rect, x, ground, z, sea, palette);
        return;
    }
    dredge_hull(sink, x, ground, z, sea);
    let y = sea.max(ground);
    let along_x = rect.width() >= rect.depth();
    let length = if along_x { rect.width() } else { rect.depth() };
    let beam = if along_x { rect.depth() } else { rect.width() };
    let along = if along_x {
        x - rect.min_x
    } else {
        z - rect.min_z
    };
    let across = if along_x {
        z - rect.min_z
    } else {
        x - rect.min_x
    };
    let mid = (beam - 1) / 2;
    let from_keel = (across - mid).abs();
    let half = hull_half_beam(along, length, mid);
    if from_keel > half {
        if slip {
            place_slipway(sink, plan, x, ground, z, palette);
        } else {
            sink.put(x, y, z, Block::WATER.default_state);
        }
        return;
    }
    let bow = along <= 4;
    let stern = along >= length - 4;
    let rise = sheer_rise(along, length);
    let draft = if bow || stern { 1 } else { 2 };
    let dark = (along + from_keel) % 2 == 0;
    let hull_plank = if dark {
        Block::DARK_OAK_PLANKS.default_state
    } else {
        Block::SPRUCE_PLANKS.default_state
    };
    for d in 1..=draft {
        sink.put(
            x,
            y - d,
            z,
            if from_keel == 0 {
                Block::DARK_OAK_LOG.default_state
            } else {
                hull_plank
            },
        );
    }
    let gunwale = y + 1 + rise;
    sink.put(x, y, z, hull_plank);
    sink.put(
        x,
        y + 1,
        z,
        if dark {
            Block::SPRUCE_PLANKS.default_state
        } else {
            Block::DARK_OAK_PLANKS.default_state
        },
    );
    let on_rail = from_keel == half;
    if on_rail {
        sink.put(x, gunwale, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, gunwale + 1, z, Block::DARK_OAK_FENCE.default_state);
        if along % 2 == 0 {
            sink.put(x, gunwale + 2, z, Block::IRON_CHAIN.default_state);
        }
    }
    if bow && from_keel <= half.min(2) {
        sink.put(x, gunwale + 1, z, hull_plank);
        sink.put(x, gunwale + 2, z, hull_plank);
        if from_keel == 0 {
            sink.put(x, gunwale + 3, z, Block::SPRUCE_SLAB.default_state);
        } else {
            sink.put(x, gunwale + 3, z, Block::DARK_OAK_FENCE.default_state);
        }
    }
    if bow && from_keel == 0 && along <= 1 {
        sink.put(x, gunwale + 3, z, Block::DARK_OAK_LOG.default_state);
        sink.put(x, gunwale + 4, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, gunwale + 5, z, Block::LANTERN.default_state);
    }
    if bow && along == 3 && from_keel <= 1 {
        sink.put(x, y + 5, z, Block::WHITE_WOOL.default_state);
        sink.put(x, y + 6, z, Block::WHITE_WOOL.default_state);
    }
    if stern {
        sink.put(x, y + 2, z, Block::DARK_OAK_PLANKS.default_state);
        sink.put(x, y + 3, z, Block::DARK_OAK_PLANKS.default_state);
        if on_rail {
            sink.put(x, y + 4, z, Block::DARK_OAK_FENCE.default_state);
        } else if (x + z) % 3 == 0 {
            sink.put(x, y + 4, z, Block::CHEST.default_state);
        } else {
            sink.put(x, y + 4, z, Block::SPRUCE_SLAB.default_state);
        }
        if along == length - 1 && from_keel == 0 {
            sink.put(x, y, z, Block::DARK_OAK_LOG.default_state);
            sink.put(x, y - 1, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, y - 2, z, Block::DARK_OAK_FENCE.default_state);
        }
    }
    let mast = along == length / 2 && from_keel == 0;
    let yard = along == length / 2;
    let sail = along == length / 2 + 1;
    let billow = along == length / 2 + 2;
    if mast {
        for h in 2..=16 {
            sink.put(x, y + h, z, Block::SPRUCE_LOG.default_state);
        }
        sink.put(x, y + 13, z, Block::SPRUCE_PLANKS.default_state);
        sink.put(x, y + 14, z, Block::OAK_FENCE.default_state);
    }
    if yard {
        sink.put(x, y + 12, z, Block::SPRUCE_LOG.default_state);
        sink.put(x, y + 13, z, Block::OAK_FENCE.default_state);
        if from_keel == 1 {
            sink.put(x, y + 13, z, Block::SPRUCE_SLAB.default_state);
            sink.put(x, y + 14, z, Block::OAK_FENCE.default_state);
        }
    }
    if sail && from_keel <= 2 {
        for h in 5..=11 {
            sink.put(x, y + h, z, Block::WHITE_WOOL.default_state);
        }
        sink.put(x, y + 9, z, Block::WHITE_BANNER.default_state);
    }
    if billow && (1..=2).contains(&from_keel) {
        sink.put(x, y + 8, z, Block::WHITE_WOOL.default_state);
        sink.put(x, y + 9, z, Block::WHITE_WOOL.default_state);
        sink.put(x, y + 10, z, Block::WHITE_WOOL.default_state);
    }
    if yard && on_rail {
        for h in gunwale + 2..y + 12 {
            sink.put(x, h, z, Block::OAK_FENCE.default_state);
        }
        sink.put(x, y + 11, z, Block::IRON_CHAIN.default_state);
        sink.put(x, y + 13, z, Block::IRON_CHAIN.default_state);
    } else if on_rail && !bow && !stern {
        sink.put(x, gunwale + 2, z, Block::OAK_FENCE.default_state);
        if along % 4 == 1 {
            sink.put(x, gunwale + 3, z, Block::IRON_CHAIN.default_state);
        }
    } else if from_keel == 0 && !mast && !stern && along % 2 == 0 {
        sink.put(x, y + 2, z, Block::OAK_FENCE.default_state);
    } else if !stern && !bow && !on_rail && (x + z) % 5 == 0 {
        sink.put(x, y + 2, z, Block::BARREL.default_state);
    }
    if mast {
        sink.put(x, y + 16, z, Block::WHITE_BANNER.default_state);
    }
    let _ = palette;
}

fn place_fishing_boat(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Boat);
    let (cx, cz) = rect.center();
    let sea = plan.heights.sea_level;
    dredge_hull(sink, x, ground, z, sea);
    let y = sea.max(ground);
    let along_x = rect.width() >= rect.depth();
    let length = if along_x { rect.width() } else { rect.depth() };
    let beam = if along_x { rect.depth() } else { rect.width() };
    let along = if along_x {
        x - rect.min_x
    } else {
        z - rect.min_z
    };
    let across = if along_x {
        z - rect.min_z
    } else {
        x - rect.min_x
    };
    let mid = (beam - 1) / 2;
    let from_keel = (across - mid).abs();
    let half = hull_half_beam(along, length, mid.max(1));
    if from_keel > half {
        sink.put(x, y, z, Block::WATER.default_state);
        return;
    }
    sink.put(x, y - 1, z, Block::SPRUCE_PLANKS.default_state);
    sink.put(x, y, z, Block::SPRUCE_PLANKS.default_state);
    let rail = from_keel == half;
    if rail {
        sink.put(x, y + 1, z, Block::OAK_LOG.default_state);
    } else {
        sink.put(x, y + 1, z, Block::SPRUCE_SLAB.default_state);
    }
    if x == cx && z == cz {
        for h in 2..=5 {
            sink.put(x, y + h, z, Block::OAK_FENCE.default_state);
        }
        if !plan.has_scene(x, z, crate::scenes::SceneKind::Shipyard) {
            sink.put(x, y + 6, z, Block::LANTERN.default_state);
        }
    }
    if along == length / 2 + 1
        && from_keel <= 1
        && !plan.has_scene(x, z, crate::scenes::SceneKind::Shipyard)
    {
        for h in 3..=5 {
            sink.put(x, y + h, z, Block::WHITE_WOOL.default_state);
        }
    } else if !rail && (x + z) % 3 == 0 {
        sink.put(x, y + 1, z, Block::CHEST.default_state);
    }
    let _ = palette;
}

fn place_quay(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, sea: i32, palette: &Palette) {
    let y = ground.max(sea);
    let bed = ground.min(sea).max(sink.floor_min() + 2);
    for yy in bed..y {
        sink.put(
            x,
            yy,
            z,
            if yy <= sea {
                palette.cobble
            } else {
                palette.andesite
            },
        );
    }
    sink.put(x, y - 1, z, palette.andesite);
    let timber = (x + z) % 2 == 0;
    sink.put(
        x,
        y,
        z,
        if timber {
            palette.planks
        } else {
            Block::STONE_BRICKS.default_state
        },
    );
    sink.put(
        x,
        y + 1,
        z,
        if timber {
            palette.planks
        } else {
            palette.cobble
        },
    );
    if ground < sea {
        for yy in ground + 1..=sea {
            sink.put(x, yy, z, palette.cobble);
        }
    }
    let mix = (x + z).rem_euclid(6);
    if mix == 0 {
        sink.put(x, y + 2, z, palette.brick_wall);
        sink.put(x, y + 3, z, Block::LANTERN.default_state);
    } else if mix == 1 {
        sink.put(x, y + 2, z, Block::BARREL.default_state);
    } else if mix == 2 {
        sink.put(x, y + 2, z, Block::CHEST.default_state);
    } else if mix == 3 {
        sink.put(x, y + 2, z, Block::HAY_BLOCK.default_state);
    } else {
        sink.put(x, y + 2, z, palette.brick_wall);
    }
}

fn crane_pad(plan: &TownPlan, x: i32, z: i32) -> i32 {
    let mut pad = 0;
    for dz in -1..=1 {
        for dx in -1..=1 {
            if plan.occ.kind(x + dx, z + dz) == CellKind::Crane {
                pad += 1;
            }
        }
    }
    pad
}

fn quarry_pit_near(plan: &TownPlan, x: i32, z: i32) -> Option<Rect> {
    for dz in -2..=2 {
        for dx in -2..=2 {
            if plan.occ.kind(x + dx, z + dz) == CellKind::CampCourt {
                return Some(blob_of(plan, x + dx, z + dz, CellKind::CampCourt));
            }
        }
    }
    None
}

fn quarry_crane_boom_dir(plan: &TownPlan, x: i32, z: i32) -> Dir {
    let mut best = Dir::South;
    let mut best_d = i32::MAX;
    for dir in Dir::ALL {
        for dist in 1..=8 {
            let nx = x + dir.dx() * dist;
            let nz = z + dir.dz() * dist;
            if plan.occ.kind(nx, nz) == CellKind::CampCourt && dist < best_d {
                best_d = dist;
                best = dir;
                break;
            }
        }
    }
    best
}

fn crane_mast_cell(plan: &TownPlan, x: i32, z: i32) -> (i32, i32) {
    let rect = blob_of(plan, x, z, CellKind::Crane);
    let mut best = (x, z);
    let mut best_pad = -1i32;
    for zz in rect.min_z..=rect.max_z {
        for xx in rect.min_x..=rect.max_x {
            if plan.occ.kind(xx, zz) != CellKind::Crane {
                continue;
            }
            let pad = crane_pad(plan, xx, zz);
            if pad > best_pad {
                best_pad = pad;
                best = (xx, zz);
            }
        }
    }
    best
}

fn boom_step_from_mast(x: i32, z: i32, mx: i32, mz: i32, boom: Dir) -> Option<i32> {
    (0..=12).find(|&step| mx + boom.dx() * step == x && mz + boom.dz() * step == z)
}

fn place_quarry_crane(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    const MAST: i32 = 14;
    const JIB: i32 = 12;
    let (mx, mz) = crane_mast_cell(plan, x, z);
    let boom = quarry_crane_boom_dir(plan, mx, mz);
    let mast_y = plan.heights.height(mx, mz).max(ground);
    let y = ground;
    let over_pit = crane_pad(plan, x, z) < 5;
    if over_pit && let Some(pit) = quarry_pit_near(plan, x, z) {
        write_quarry_bench(
            sink,
            plan,
            pit,
            quarry_scene_downhill(plan, mx, mz, pit),
            x,
            ground,
            z,
            palette,
            false,
        );
    } else {
        sink.put(x, y, z, Block::STONE_BRICKS.default_state);
        sink.put(x, y + 1, z, palette.cobble);
        clear_above(sink, x, y + 2, mast_y + MAST + 3, z);
    }
    let log = Block::OAK_LOG.default_state;
    let step = boom_step_from_mast(x, z, mx, mz, boom);
    let jib_y = mast_y + JIB;
    if x == mx && z == mz {
        for yy in y + 2..=mast_y + MAST {
            sink.put(x, yy, z, log);
        }
        sink.put(x, mast_y + MAST + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, mast_y + MAST + 2, z, Block::LANTERN.default_state);
        sink.put(x, jib_y, z, log);
        sink.put(x, jib_y + 1, z, log);
        // Timber trestle braces on the mast.
        sink.put(x, y + 3, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + 4, z, Block::OAK_TRAPDOOR.default_state);
        return;
    }
    let pad = crane_pad(plan, x, z);
    if pad >= 3 && step.is_none_or(|d| d < 1) {
        sink.put(x, y + 2, z, palette.log);
        sink.put(x, y + 3, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + 4, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + 5, z, palette.slab);
    }
    if let Some(dist) = step.filter(|&d| d >= 1) {
        let drop = dist / 2;
        let lo = jib_y - drop;
        sink.put(x, lo, z, log);
        sink.put(x, lo + 1, z, log);
        if dist == 1 {
            sink.put(x, lo - 1, z, Block::OAK_FENCE.default_state);
            sink.put(x, lo - 2, z, Block::OAK_TRAPDOOR.default_state);
        }
        if dist >= 4 {
            // Fence rope so the hanging ashlar stays 6-connected to the jib.
            let rope = 5 + dist / 3;
            for dy in 1..=rope {
                sink.put(x, lo - dy, z, Block::OAK_FENCE.default_state);
            }
            sink.put(x, lo - rope - 1, z, palette.bricks);
            sink.put(x, lo - rope - 2, z, palette.mossy_bricks);
        }
    }
}

fn shipyard_crane_boom_dir(plan: &TownPlan, x: i32, z: i32) -> Dir {
    let (mx, mz) = shipyard_crane_mast_cell(plan, x, z);
    let mut best = Dir::South;
    let mut best_n = 0;
    for dir in Dir::ALL {
        let mut n = 0;
        for step in 1..=12 {
            let nx = mx + dir.dx() * step;
            let nz = mz + dir.dz() * step;
            if plan.occ.kind(nx, nz) == CellKind::Crane {
                n += 1;
            } else {
                break;
            }
        }
        if n > best_n {
            best_n = n;
            best = dir;
        }
    }
    if best_n == 0
        && let Some(slip) = slip_rect_near(plan, mx, mz)
    {
        return slip_water_dir(plan, slip);
    }
    best
}

fn shipyard_crane_mast_cell(plan: &TownPlan, x: i32, z: i32) -> (i32, i32) {
    let rect = blob_of(plan, x, z, CellKind::Crane);
    let mut best = (x, z);
    let mut best_score = i32::MIN;
    for zz in rect.min_z..=rect.max_z {
        for xx in rect.min_x..=rect.max_x {
            if plan.occ.kind(xx, zz) != CellKind::Crane {
                continue;
            }
            let pad = crane_pad(plan, xx, zz);
            let dry = i32::from(plan.heights.is_dry(xx, zz));
            let score = dry * 80 + pad;
            if score > best_score {
                best_score = score;
                best = (xx, zz);
            }
        }
    }
    best
}

fn place_shipyard_crane(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let (mx, mz) = shipyard_crane_mast_cell(plan, x, z);
    let boom = shipyard_crane_boom_dir(plan, mx, mz);
    let mast_y = shipyard_bench_y(plan, mx, mz)
        .max(plan.heights.height(mx, mz))
        .max(sea);
    let y = shipyard_bench_y(plan, x, z).max(ground).max(sea);
    let dry = plan.heights.is_dry(x, z);
    let mast = Block::OAK_LOG.default_state;
    let jib_log = Block::OAK_LOG.default_state;
    let on_boom = boom_step_from_mast(x, z, mx, mz, boom);
    if x == mx && z == mz {
        let bed = plan.heights.height(x, z).min(ground).min(y);
        let lo = bed.max(sink.floor_min() + 2);
        for yy in lo..=y {
            sink.put(x, yy, z, palette.log);
        }
        sink.put(x, y + 1, z, palette.planks);
        clear_above(sink, x, y + 2, mast_y + SHIPYARD_CRANE_MAST + 2, z);
        for yy in y + 2..=mast_y + SHIPYARD_CRANE_MAST {
            sink.put(x, yy, z, mast);
        }
        let attach = mast_y + SHIPYARD_CRANE_JIB_BASE;
        sink.put(x, attach, z, jib_log);
        sink.put(x, attach + 1, z, jib_log);
        sink.put(
            x,
            mast_y + SHIPYARD_CRANE_MAST + 1,
            z,
            Block::OAK_FENCE.default_state,
        );
        return;
    }
    if dry {
        let bed = plan.heights.height(x, z).min(ground).min(y);
        let lo = bed.max(sink.floor_min() + 2);
        for yy in lo..=y {
            sink.put(x, yy, z, palette.log);
        }
        sink.put(x, y + 1, z, palette.planks);
        clear_above(sink, x, y + 2, mast_y + SHIPYARD_CRANE_MAST + 2, z);
        if on_boom.is_none_or(|d| d < 1) {
            sink.put(x, y + 2, z, palette.fence);
            sink.put(x, y + 3, z, palette.fence);
            sink.put(x, y + 4, z, palette.slab);
            if (x - mx).abs() + (z - mz).abs() == 1 {
                sink.put(x, y + 2, z, palette.log);
            }
        }
    }
    if let Some(dist) = on_boom.filter(|&d| d >= 1) {
        let lo = mast_y + SHIPYARD_CRANE_JIB_BASE + dist - 1;
        let hi = lo + 1;
        sink.put(x, lo, z, jib_log);
        sink.put(x, hi, z, jib_log);
        sink.put(x, hi + 1, z, stair_state(palette.stairs, boom));
        if dist >= 3 {
            sink.put(x, lo - 1, z, Block::OAK_LOG.default_state);
            sink.put(x, lo - 2, z, Block::BARREL.default_state);
            for dy in 3..=7 {
                let cy = lo - dy;
                if cy > y + 2 && cy > sea + 1 {
                    sink.put(x, cy, z, Block::IRON_CHAIN.default_state);
                }
            }
        }
    }
}

fn place_crane(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    if plan
        .scene_at(x, z)
        .is_some_and(|scene| scene.kind == crate::scenes::SceneKind::Quarry)
    {
        place_quarry_crane(sink, plan, x, ground, z, palette);
        return;
    }
    if crate::fortress::layout_for_plan(plan, x, z)
        .is_some_and(|layout| layout.crane.contains(x, z))
    {
        place_mine_windlass(sink, plan, x, ground, z, palette);
        return;
    }
    if plan.has_scene(x, z, crate::scenes::SceneKind::Shipyard) {
        place_shipyard_crane(sink, plan, x, ground, z, sea, palette);
        return;
    }
    place_harbour_jib_crane(sink, plan, x, ground, z, sea, palette);
}

fn place_mine_windlass(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Crane);
    let (cx, cz) = rect.center();
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 12, z);
    if x == cx && z == cz {
        for y in ground + 1..=ground + 8 {
            sink.put(x, y, z, Block::OAK_LOG.default_state);
        }
        sink.put(x, ground + 9, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 10, z, Block::LANTERN.default_state);
        return;
    }
    if (x - cx).abs() + (z - cz).abs() == 1 {
        sink.put(x, ground + 6, z, Block::OAK_LOG.default_state);
        sink.put(x, ground + 5, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 4, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 3, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, ground + 2, z, Block::BARREL.default_state);
        return;
    }
    if rect.on_edge(x, z) {
        sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
    }
}

fn harbour_crane_boom_dir(plan: &TownPlan, x: i32, z: i32) -> Dir {
    let (mx, mz) = crane_mast_cell(plan, x, z);
    let mut best = Dir::South;
    let mut best_n = 0;
    for dir in Dir::ALL {
        let mut n = 0;
        for step in 1..=8 {
            let nx = mx + dir.dx() * step;
            let nz = mz + dir.dz() * step;
            if plan.occ.kind(nx, nz) == CellKind::Crane {
                n += 1;
            } else {
                break;
            }
        }
        if n > best_n {
            best_n = n;
            best = dir;
        }
    }
    if best_n == 0 {
        for dir in Dir::ALL {
            for dist in 1..=8 {
                let nx = mx + dir.dx() * dist;
                let nz = mz + dir.dz() * dist;
                if matches!(
                    plan.occ.kind(nx, nz),
                    CellKind::Ship | CellKind::Boat | CellKind::Harbor | CellKind::Dock
                ) || !plan.heights.is_dry(nx, nz)
                {
                    return dir;
                }
            }
        }
    }
    best
}

fn place_harbour_jib_crane(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    const MAST: i32 = 13;
    const JIB: i32 = 11;
    let (mx, mz) = crane_mast_cell(plan, x, z);
    let boom = harbour_crane_boom_dir(plan, mx, mz);
    let y = ground.max(sea);
    let mast_y = plan.heights.height(mx, mz).max(y);
    let bed = plan
        .heights
        .height(x, z)
        .min(ground)
        .max(sink.floor_min() + 2);
    let log = Block::OAK_LOG.default_state;
    if !plan.heights.is_dry(x, z) || ground < sea {
        for yy in bed..=y {
            sink.put(x, yy, z, palette.cobble);
        }
    } else {
        sink.put(x, y, z, Block::STONE_BRICKS.default_state);
        sink.put(x, y + 1, z, palette.cobble);
    }
    clear_above(sink, x, y + 2, mast_y + MAST + 3, z);
    let step = boom_step_from_mast(x, z, mx, mz, boom);
    let jib_y = mast_y + JIB;
    if x == mx && z == mz {
        for h in 2..=MAST {
            sink.put(x, y + h, z, log);
        }
        sink.put(x, y + MAST + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + MAST + 2, z, Block::LANTERN.default_state);
        sink.put(x, jib_y, z, log);
        sink.put(x, jib_y + 1, z, log);
        sink.put(x, y + 3, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + 4, z, Block::OAK_TRAPDOOR.default_state);
        return;
    }
    let pad = crane_pad(plan, x, z);
    if plan.heights.is_dry(x, z) && pad >= 3 && step.is_none_or(|d| d < 1) {
        sink.put(x, y + 2, z, palette.log);
        sink.put(x, y + 3, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + 4, z, Block::OAK_FENCE.default_state);
        sink.put(x, y + 5, z, palette.slab);
    }
    if let Some(dist) = step.filter(|&d| d >= 1) {
        // Keep the jib at one height so a skipped boom cell cannot leave
        // a knight-move gap between logs.
        sink.put(x, jib_y, z, log);
        sink.put(x, jib_y + 1, z, log);
        if dist == 1 {
            sink.put(x, jib_y - 1, z, Block::OAK_FENCE.default_state);
            sink.put(x, jib_y - 2, z, Block::OAK_TRAPDOOR.default_state);
        }
        if dist >= 3 {
            let rope = 4 + dist / 2;
            for dy in 1..=rope {
                let cy = jib_y - dy;
                if cy > y + 2 && cy > sea + 1 {
                    sink.put(x, cy, z, Block::OAK_FENCE.default_state);
                }
            }
            let hook = (jib_y - rope - 1).max(sea + 2);
            sink.put(x, hook, z, Block::BARREL.default_state);
        }
    }
}

fn place_breakwater(
    sink: &mut impl BlockSink,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let top = sea.max(ground);
    for y in (top - 2).max(sink.floor_min() + 2)..=top + 1 {
        let mix = (x.wrapping_mul(5) + z + y) as u8 % 3;
        sink.put(
            x,
            y,
            z,
            if mix == 0 {
                Block::STONE_BRICKS.default_state
            } else if mix == 1 {
                palette.cobble
            } else {
                palette.andesite
            },
        );
    }
    if (x + z) % 4 == 0 {
        sink.put(x, top + 2, z, palette.brick_wall);
    }
}

fn place_bandit_ravine(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let across = matches!(plan.occ.kind(x + 1, z), CellKind::SiegeTrench)
        && matches!(plan.occ.kind(x - 1, z), CellKind::SiegeTrench);
    let along = matches!(plan.occ.kind(x, z + 1), CellKind::SiegeTrench)
        && matches!(plan.occ.kind(x, z - 1), CellKind::SiegeTrench);
    let keel = across || along;
    let depth = if keel { 5 } else { 3 };
    let bed = ground - depth;
    sink.put(x, bed, z, palette.andesite);
    if keel && (x + z) % 4 == 0 {
        sink.put(x, bed + 1, z, Block::WATER.default_state);
    } else {
        sink.put(x, bed + 1, z, Block::COARSE_DIRT.default_state);
    }
    for y in bed + 2..=ground {
        sink.put(x, y, z, Block::AIR.default_state);
    }
    if !keel {
        sink.put(x, ground - 1, z, palette.cobble);
    }
    let crossing = Dir::ALL.iter().any(|dir| {
        matches!(
            plan.occ.kind(x + dir.dx(), z + dir.dz()),
            CellKind::CampCourt | CellKind::PalisadeGate
        )
    });
    if crossing {
        sink.put(x, ground, z, Block::SPRUCE_LOG.default_state);
        sink.put(x, ground + 1, z, Block::SPRUCE_FENCE.default_state);
        return;
    }
    clear_above(sink, x, ground + 1, ground + 6, z);
}

fn place_siege_trench(sink: &mut impl BlockSink, x: i32, ground: i32, z: i32, palette: &Palette) {
    sink.put(x, ground - 2, z, palette.andesite);
    sink.put(x, ground - 1, z, Block::COARSE_DIRT.default_state);
    sink.put(x, ground, z, Block::AIR.default_state);
    if (x + z) % 3 == 0 {
        sink.put(x, ground - 1, z, Block::COBBLESTONE.default_state);
    }
    clear_above(sink, x, ground + 1, ground + 6, z);
}

fn place_city_ditch(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let sea = plan.heights.sea_level;
    let wet = plan.heights.height(x, z) <= sea + 2 || !plan.heights.is_dry(x, z);
    if wet {
        let water_y = sea.min(ground);
        for y in water_y - 3..=water_y {
            sink.put(x, y, z, Block::WATER.default_state);
        }
        sink.put(x, water_y - 4, z, palette.andesite);
        let inner = Dir::ALL.iter().any(|dir| {
            matches!(
                plan.occ.kind(x + dir.dx(), z + dir.dz()),
                CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
            )
        });
        if inner {
            sink.put(x, water_y, z, palette.city_masonry(1));
            sink.put(x, water_y + 1, z, palette.city_masonry(2));
            if (x + z) & 1 == 0 {
                sink.put(x, water_y + 2, z, palette.brick_wall);
            }
        }
        clear_above(sink, x, water_y + 1, water_y + 8, z);
        return;
    }
    sink.put(x, ground - 3, z, palette.andesite);
    sink.put(x, ground - 2, z, Block::COARSE_DIRT.default_state);
    sink.put(x, ground - 1, z, Block::COARSE_DIRT.default_state);
    sink.put(x, ground, z, Block::AIR.default_state);
    if (x + z) % 4 == 0 {
        sink.put(x, ground - 1, z, palette.cobble);
    } else if (x + z) % 4 == 2 {
        sink.put(x, ground - 1, z, palette.mossy);
    }
    clear_above(sink, x, ground + 1, ground + 8, z);
}

fn in_frontier(plan: &TownPlan, x: i32, z: i32) -> bool {
    plan.scenes
        .iter()
        .any(|scene| scene.kind == crate::scenes::SceneKind::Frontier && scene.rect.contains(x, z))
}

fn in_cathedral_city(plan: &TownPlan, x: i32, z: i32) -> bool {
    plan.has_scene(x, z, crate::scenes::SceneKind::CathedralCity)
}

fn in_caravanserai(plan: &TownPlan, x: i32, z: i32) -> bool {
    plan.scenes.iter().any(|scene| {
        scene.kind == crate::scenes::SceneKind::Caravanserai && scene.rect.contains(x, z)
    })
}

fn place_minaret(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let rect = blob_of(plan, x, z, CellKind::TownTower);
    let (cx, cz) = rect.center();
    let dist = (x - cx).abs().max((z - cz).abs());
    let top = floor + 16;
    if dist == 0 {
        for y in floor..=top + 4 {
            sink.put(x, y, z, palette.bricks);
        }
        sink.put(x, top + 5, z, palette.brick_wall);
        sink.put(x, top + 6, z, Block::LANTERN.default_state);
        return;
    }
    for y in floor..=top {
        sink.put(x, y, z, palette.bricks);
    }
    if (x + z) % 2 == 0 {
        sink.put(x, floor + 8, z, Block::GLASS_PANE.default_state);
        sink.put(x, floor + 12, z, Block::GLASS_PANE.default_state);
    }
    let roof_y = top + 1 + (2 - dist).max(0) * 2;
    for y in top + 1..roof_y {
        sink.put(x, y, z, roof_cap_block(palette));
    }
    let dir = if (x - cx).abs() >= (z - cz).abs() {
        if x < cx { Dir::West } else { Dir::East }
    } else if z < cz {
        Dir::North
    } else {
        Dir::South
    };
    sink.put(x, roof_y, z, stair_state(palette.roof, dir));
}

fn place_scarred_curtain(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let mix = (x.wrapping_mul(17) + z.wrapping_mul(11) + plan.seed as i32).unsigned_abs();
    let height = if mix % 5 == 0 { 3 } else { 6 };
    let top = floor + height;
    for y in floor..=top {
        let v = ((x.wrapping_mul(3) + z + y) as u8) & 15;
        sink.put(x, y, z, palette.foundation(v % 5 == 0));
    }
    if mix % 4 == 0 {
        for y in floor + 2..=floor + 4 {
            sink.put(x, y, z, Block::AIR.default_state);
        }
        sink.put(x, floor + 1, z, Block::COBBLESTONE.default_state);
        sink.put(x, ground + 1, z, Block::COBBLESTONE.default_state);
    }
    if mix % 3 == 0 {
        sink.put(x, ground, z, Block::COAL_BLOCK.default_state);
        sink.put(x, ground + 1, z, Block::CAMPFIRE.default_state);
    }
    if mix % 2 == 0 {
        sink.put(x, top + 1, z, palette.brick_wall);
    }
}

fn place_collapsed_tower(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let mix = (x.wrapping_mul(23) + z.wrapping_mul(5) + plan.seed as i32).unsigned_abs();
    let top = floor + 5 + (mix % 4) as i32;
    let edge = Dir::ALL
        .iter()
        .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::TownTower);
    if edge {
        for y in floor..=top {
            if mix % 3 == 0 && y >= top - 2 {
                sink.put(x, y, z, Block::COBBLESTONE.default_state);
            } else {
                sink.put(x, y, z, palette.foundation(false));
            }
        }
        if mix % 2 == 0 {
            sink.put(x, ground + 1, z, Block::COBBLESTONE.default_state);
        }
    } else {
        sink.put(x, floor, z, palette.planks);
        clear_above(sink, x, floor + 1, top - 1, z);
        sink.put(x, top, z, Block::COBBLESTONE.default_state);
    }
}

fn apply_column_damage(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    z: i32,
    kind: CellKind,
    floor: i32,
    ground: i32,
    palette: &Palette,
) {
    let state = crate::damage::damage_state_for_plan(plan);
    if !state.is_damaged() {
        return;
    }
    let ruined = state == crate::damage::DamageState::Ruined;
    let mix = (x.wrapping_mul(29) + z.wrapping_mul(13) + plan.seed as i32).unsigned_abs();
    let hole = if ruined { mix % 3 == 0 } else { mix % 5 == 0 };
    match kind {
        CellKind::TownWall
        | CellKind::CastleWall
        | CellKind::CastleInnerWall
        | CellKind::TownTower
        | CellKind::CastleTower => {
            if hole {
                for y in floor + 2..=floor + 4 {
                    sink.put(x, y, z, Block::AIR.default_state);
                }
                sink.put(x, ground + 1, z, Block::COBBLESTONE.default_state);
            }
            if mix % 4 == 0 {
                sink.put(x, ground, z, Block::COAL_BLOCK.default_state);
            }
        }
        CellKind::Building if hole => {
            sink.put(x, ground, z, Block::COAL_BLOCK.default_state);
            if ruined {
                sink.put(x, floor + 3, z, Block::AIR.default_state);
                sink.put(x, floor + 4, z, Block::AIR.default_state);
            }
        }
        _ => {}
    }
    let _ = palette;
}

fn place_tourney_list(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, Block::SAND.default_state);
    clear_above(sink, x, ground + 1, ground + 6, z);
    let rect = blob_of(plan, x, z, CellKind::TourneyList);
    let along_x = rect.width() >= rect.depth();
    let (cx, cz) = rect.center();
    let rail = if along_x { z == cz } else { x == cx };
    let outer = if along_x {
        z == rect.min_z || z == rect.max_z
    } else {
        x == rect.min_x || x == rect.max_x
    };
    let along = if along_x {
        x - rect.min_x
    } else {
        z - rect.min_z
    };
    let last = if along_x {
        rect.width() - 1
    } else {
        rect.depth() - 1
    };
    let end = along == 0 || along == last;
    if outer {
        sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::OAK_FENCE.default_state);
        if end {
            sink.put(x, ground + 3, z, palette.log);
            sink.put(x, ground + 4, z, Block::RED_BANNER.default_state);
        }
        return;
    }
    if end && rail {
        sink.put(x, ground + 1, z, Block::OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::OAK_FENCE_GATE.default_state);
        sink.put(x, ground + 3, z, Block::OAK_FENCE.default_state);
        return;
    }
    if rail {
        sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + 2, z, Block::WHITE_WOOL.default_state);
        if along % 8 == 0 {
            sink.put(x, ground + 2, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, ground + 3, z, Block::YELLOW_BANNER.default_state);
        }
    }
}

fn place_tourney_pavilion(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.path);
    let rect = blob_of(plan, x, z, CellKind::Tent);
    let along_x = rect.width() >= rect.depth();
    let (cx, cz) = rect.center();
    let ridge_dist = if along_x {
        (z - cz).abs()
    } else {
        (x - cx).abs()
    };
    let h = (7 - ridge_dist).max(4);
    let stripe = if along_x { x } else { z };
    let owner = crate::siege::TownOwner::kingdom(&crate::faction::KingdomId::for_cell(
        plan.origin.cell_x,
        plan.origin.cell_z,
    ));
    let dye = (rect.min_x + rect.min_z).rem_euclid(4);
    let (a, b, pennant) = match dye {
        0 => (
            crate::siege::owner_wool(&owner).default_state,
            Block::WHITE_WOOL.default_state,
            crate::siege::owner_banner(&owner).default_state,
        ),
        1 => (
            crate::siege::owner_wool(&owner).default_state,
            Block::YELLOW_WOOL.default_state,
            Block::YELLOW_BANNER.default_state,
        ),
        2 => (
            Block::RED_WOOL.default_state,
            Block::WHITE_WOOL.default_state,
            Block::RED_BANNER.default_state,
        ),
        _ => (
            Block::BLUE_WOOL.default_state,
            Block::WHITE_WOOL.default_state,
            Block::BLUE_BANNER.default_state,
        ),
    };
    let wool = if stripe % 2 == 0 { a } else { b };
    let edge = rect.on_edge(x, z);
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + h {
            sink.put(x, y, z, Block::DARK_OAK_FENCE.default_state);
        }
        sink.put(x, ground + h, z, wool);
        sink.put(x, ground + h + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + h + 2, z, pennant);
        return;
    }
    if edge {
        for y in ground + 1..=ground + h {
            sink.put(x, y, z, wool);
        }
        return;
    }
    // Fill the canopy so adjacent columns still 6-connect when the pad steps.
    for y in ground + 2..=ground + h {
        sink.put(x, y, z, wool);
    }
    if ridge_dist == 0 && x == cx && z == cz {
        sink.put(x, ground + 1, z, Block::CHEST.default_state);
        sink.put(x, ground + h + 1, z, Block::DARK_OAK_FENCE.default_state);
        sink.put(x, ground + h + 2, z, pennant);
    }
}

fn place_tourney_armoury(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.path);
    let rect = blob_of(plan, x, z, CellKind::WarTent);
    let along_x = rect.width() >= rect.depth();
    let (cx, cz) = rect.center();
    let ridge_dist = if along_x {
        (z - cz).abs()
    } else {
        (x - cx).abs()
    };
    let h = (5 - ridge_dist).max(3);
    let stripe = if along_x { x } else { z };
    let wool = if stripe % 2 == 0 {
        Block::YELLOW_WOOL.default_state
    } else {
        Block::BLACK_WOOL.default_state
    };
    if rect.is_corner(x, z) {
        for y in ground + 1..=ground + h {
            sink.put(x, y, z, Block::DARK_OAK_FENCE.default_state);
        }
        sink.put(x, ground + h, z, wool);
        sink.put(x, ground + h + 1, z, Block::BLACK_BANNER.default_state);
        return;
    }
    if rect.on_edge(x, z) {
        for y in ground + 1..=ground + h {
            sink.put(x, y, z, wool);
        }
        if (x + z) % 2 == 0 {
            sink.put(x, ground + 1, z, Block::IRON_BARS.default_state);
        }
        return;
    }
    for y in ground + 2..=ground + h {
        sink.put(x, y, z, wool);
    }
    if x == cx && z == cz {
        sink.put(x, ground + 1, z, Block::ANVIL.default_state);
        sink.put(x, ground + h + 1, z, Block::YELLOW_BANNER.default_state);
    } else if (x + z) % 2 == 0 {
        sink.put(x, ground + 1, z, Block::GRINDSTONE.default_state);
    } else {
        sink.put(x, ground + 1, z, Block::BARREL.default_state);
    }
}

fn place_royal_box(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    rect: Rect,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let owner = crate::siege::TownOwner::kingdom(&crate::faction::KingdomId::for_cell(
        plan.origin.cell_x,
        plan.origin.cell_z,
    ));
    let cloth = crate::siege::owner_wool(&owner).default_state;
    let flag = crate::siege::owner_banner(&owner).default_state;
    let floor = ground + 2;
    let eaves = floor + 3;
    let pitch = 1;
    let (roof_y, _) = gable_roof_y_pitch(rect, x, z, eaves, 1, pitch);
    foundation(sink, x, floor, ground, z, palette);
    sink.put(x, floor, z, palette.planks);
    let edge = rect.on_edge(x, z);
    let (cx, cz) = rect.center();
    if rect.is_corner(x, z) {
        for y in ground + 1..=roof_y {
            sink.put(x, y, z, palette.log);
        }
        sink.put(x, roof_y + 1, z, flag);
    } else if edge {
        for y in floor + 1..=roof_y {
            sink.put(
                x,
                y,
                z,
                if (y - floor) % 2 == 0 {
                    palette.planks
                } else {
                    palette.fence
                },
            );
        }
        if (x + z) % 3 == 0 {
            sink.put(x, eaves + 1, z, flag);
        }
        // Stairs down to the lists on the long inner edge.
        let list_side = Dir::ALL.iter().any(|dir| {
            plan.occ.kind(x + dir.dx(), z + dir.dz()) == CellKind::TourneyList
                || plan.occ.kind(x + dir.dx() * 2, z + dir.dz() * 2) == CellKind::TourneyList
        });
        if list_side {
            sink.put(x, ground + 1, z, stair_state(palette.stairs, Dir::South));
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 1, z);
        if x == cx && z == cz {
            sink.put(x, floor + 1, z, Block::OAK_STAIRS.default_state);
            sink.put(x, roof_y - 1, z, Block::LANTERN.default_state);
        } else if (x + z) % 4 == 0 {
            sink.put(x, floor + 1, z, cloth);
        }
    }
    place_roof_pitched(sink, rect, x, eaves, z, palette, 1, pitch);
    if (x == cx && (z == rect.min_z || z == rect.max_z))
        || (z == cz && (x == rect.min_x || x == rect.max_x))
    {
        sink.put(x, roof_y + 1, z, flag);
    }
}

fn place_tourney_stand(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::TourneyStand);
    if rect.width() <= 8 && rect.depth() <= 6 {
        place_royal_box(sink, plan, rect, x, ground, z, palette);
        return;
    }
    let (cx, cz) = rect.center();
    let face = if rect.width() >= rect.depth() {
        if matches!(plan.occ.kind(cx, rect.min_z - 2), CellKind::TourneyList)
            || matches!(plan.occ.kind(cx, rect.min_z - 1), CellKind::TourneyList)
        {
            Dir::North
        } else {
            Dir::South
        }
    } else if matches!(plan.occ.kind(rect.min_x - 2, cz), CellKind::TourneyList)
        || matches!(plan.occ.kind(rect.min_x - 1, cz), CellKind::TourneyList)
    {
        Dir::West
    } else {
        Dir::East
    };
    let from_front = match face {
        Dir::North => z - rect.min_z,
        Dir::South => rect.max_z - z,
        Dir::West => x - rect.min_x,
        Dir::East => rect.max_x - x,
    };
    let depth = if rect.width() >= rect.depth() {
        rect.depth()
    } else {
        rect.width()
    };
    let max_tier = (depth - 1).clamp(2, 4);
    let tier = from_front.clamp(0, max_tier);
    sink.put(x, ground, z, palette.planks);
    let y = ground + 1 + tier;
    let roof_y = ground + max_tier + 3;
    clear_above(sink, x, y + 1, roof_y + 2, z);
    sink.put(x, y, z, stair_state(palette.stairs, face));
    if tier >= 1 {
        sink.put(x, y, z, palette.planks);
    }
    let back = tier == max_tier;
    let post = back || rect.is_corner(x, z) || (along_post(rect, x, z) && tier == 0);
    if post {
        for yy in y + 1..=roof_y {
            sink.put(x, yy, z, palette.log);
        }
    }
    sink.put(x, roof_y, z, palette.slab);
    if back {
        sink.put(x, y + 1, z, palette.fence);
        if (x + z) % 4 == 0 {
            sink.put(x, roof_y + 1, z, Block::RED_BANNER.default_state);
        }
    }
}

fn along_post(rect: Rect, x: i32, z: i32) -> bool {
    if rect.width() >= rect.depth() {
        (x - rect.min_x) % 4 == 0
    } else {
        (z - rect.min_z) % 4 == 0
    }
}

fn place_water_wheel(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    const WHEEL_R: i32 = 5;
    let sea = plan.heights.sea_level;
    let water_y = plan.heights.height(x, z).min(sea).max(ground.min(sea));
    let mill = plan
        .lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Watermill)
        .min_by_key(|lot| {
            let (cx, cz) = lot.rect.center();
            (x - cx).abs() + (z - cz).abs()
        });
    let (along, out) = mill.map_or_else(
        || {
            let blob = blob_of(plan, x, z, CellKind::WaterWheel);
            let (cx, cz) = blob.center();
            if blob.width() >= blob.depth() {
                (x - cx, (z - blob.min_z).min(blob.max_z - z) + 1)
            } else {
                (z - cz, (x - blob.min_x).min(blob.max_x - x) + 1)
            }
        },
        |mill| {
            let (cx, cz) = mill.rect.center();
            let along = if matches!(mill.facing, Dir::East | Dir::West) {
                z - cz
            } else {
                x - cx
            };
            let out = match mill.facing {
                Dir::West => x - mill.rect.max_x,
                Dir::East => mill.rect.min_x - x,
                Dir::North => z - mill.rect.max_z,
                Dir::South => mill.rect.min_z - z,
            };
            (along, out)
        },
    );
    // Carve a well so bank dirt cannot hide the disk.
    let hub = sea;
    clear_above(sink, x, hub - WHEEL_R, hub + WHEEL_R + 2, z);
    sink.put(x, water_y.saturating_sub(1), z, palette.cobble);
    if water_y <= sea {
        sink.put(x, water_y, z, Block::WATER.default_state);
        for y in (water_y + 1)..=(hub + WHEEL_R + 2) {
            sink.put(x, y, z, Block::AIR.default_state);
        }
    }
    if out <= 2 {
        // Gap and visible axle standing out from the mill wall.
        if along == 0 {
            sink.put(x, hub, z, Block::STRIPPED_OAK_LOG.default_state);
        }
        return;
    }
    // Standing disk, at least 9 across, half below the waterline.
    for dy in -WHEEL_R..=WHEEL_R {
        let d2 = along * along + dy * dy;
        if d2 > WHEEL_R * WHEEL_R {
            continue;
        }
        let y = hub + dy;
        let on_axis = along == 0 || dy == 0;
        let on_diag = along.abs() == dy.abs();
        let spoke = on_axis || on_diag;
        let rim = d2 >= (WHEEL_R - 1) * (WHEEL_R - 1);
        let paddle = rim && spoke;
        let hub_cell = along == 0 && dy == 0;
        // Fill the disk (pale birch) so an iso at 45° still reads as a wheel,
        // not a handful of rim planks beside the mill.
        let block = if hub_cell {
            Block::STRIPPED_OAK_LOG.default_state
        } else if paddle {
            Block::DARK_OAK_PLANKS.default_state
        } else if rim {
            Block::STRIPPED_DARK_OAK_LOG.default_state
        } else {
            Block::BIRCH_PLANKS.default_state
        };
        sink.put(x, y, z, block);
    }
}

fn place_shrine(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.cobble);
    clear_above(sink, x, ground + 1, ground + 6, z);
    if plan.has_scene(x, z, crate::scenes::SceneKind::BanditWarCamp) {
        let rect = blob_of(plan, x, z, CellKind::Shrine);
        let (cx, cz) = rect.center();
        if x == cx && z == cz {
            sink.put(x, ground + 1, z, Block::OAK_LOG.default_state);
            sink.put(x, ground + 2, z, Block::OAK_TRAPDOOR.default_state);
            sink.put(x, ground + 3, z, Block::RED_WOOL.default_state);
        } else if rect.on_edge(x, z) {
            sink.put(x, ground + 1, z, Block::DARK_OAK_FENCE.default_state);
            sink.put(x, ground + 2, z, Block::DARK_OAK_FENCE.default_state);
        } else {
            sink.put(x, ground + 1, z, Block::CAULDRON.default_state);
        }
        return;
    }
    let centre = Dir::ALL
        .iter()
        .all(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) == CellKind::Shrine);
    sink.put(x, ground + 1, z, palette.bricks);
    if centre {
        sink.put(x, ground + 2, z, palette.brick_wall);
        sink.put(x, ground + 3, z, palette.brick_wall);
        sink.put(x, ground + 4, z, palette.brick_wall);
        sink.put(x, ground + 5, z, Block::RED_BANNER.default_state);
    } else {
        let face = Dir::ALL
            .iter()
            .copied()
            .find(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::Shrine)
            .unwrap_or(Dir::South);
        sink.put(x, ground + 2, z, stair_state(palette.brick_stairs, face));
        if (x + z) % 3 == 0 {
            sink.put(x, ground + 3, z, Block::LANTERN.default_state);
        }
    }
}

fn place_field_wall(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.grass);
    clear_above(sink, x, ground + 1, ground + 4, z);
    if plan.has_scene(x, z, crate::scenes::SceneKind::HuntingLodge) {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
        if (x + z) % 5 == 0 {
            sink.put(x, ground + 3, z, palette.log);
        }
        return;
    }
    sink.put(x, ground + 1, z, palette.cobble);
    if (x + z) % 2 == 0 {
        sink.put(x, ground + 2, z, palette.cobble_wall);
    } else {
        sink.put(x, ground + 2, z, palette.andesite);
    }
}

fn mill_channel(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::MillRace | CellKind::Sluice | CellKind::WaterWheel | CellKind::Harbor
    )
}

fn place_mill_race(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let water_y = sea.min(ground + 1);
    sink.put(x, water_y - 1, z, palette.cobble);
    let bank = Dir::ALL
        .iter()
        .any(|dir| !mill_channel(plan.occ.kind(x + dir.dx(), z + dir.dz())));
    if bank {
        sink.put(x, water_y, z, palette.cobble);
        sink.put(x, water_y + 1, z, palette.cobble_wall);
        clear_above(sink, x, water_y + 2, water_y + 8, z);
    } else {
        sink.put(x, water_y, z, Block::WATER.default_state);
        clear_above(sink, x, water_y + 1, water_y + 8, z);
    }
}

fn place_sluice(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    place_mill_race(sink, plan, x, ground, z, sea, palette);
    let water_y = sea.min(ground + 1);
    sink.put(x, water_y + 1, z, Block::OAK_TRAPDOOR.default_state);
    sink.put(x, water_y + 2, z, palette.fence);
}

fn place_retaining(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let planned = plan.heights.height(x, z).max(ground);
    sink.put(x, ground, z, palette.cobble);
    for y in ground + 1..=planned.min(ground + 4) {
        sink.put(x, y, z, palette.cobble);
    }
    sink.put(x, ground + 1, z, palette.cobble);
    terrace_edge(sink, plan, x, ground, z, palette);
    clear_above(sink, x, ground + 5, ground + 10, z);
    if (x + z) % 5 == 0 {
        sink.put(x, ground + 5, z, Block::LANTERN.default_state);
    }
}

fn place_vine(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    sink.put(x, ground, z, palette.grass);
    terrace_edge(sink, plan, x, ground, z, palette);
    let mix = (x + z).rem_euclid(4);
    match mix {
        0 => {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(x, ground + 2, z, palette.fence);
            sink.put(x, ground + 3, z, palette.leaves);
            sink.put(x, ground + 4, z, Block::PURPLE_WOOL.default_state);
        }
        1 => {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(x, ground + 2, z, palette.leaves);
            sink.put(x, ground + 3, z, palette.leaves);
        }
        2 => {
            sink.put(x, ground + 1, z, Block::SWEET_BERRY_BUSH.default_state);
            sink.put(x, ground + 2, z, palette.leaves);
        }
        _ => {
            sink.put(x, ground + 1, z, palette.fence);
            sink.put(x, ground + 2, z, palette.leaves);
            sink.put(x, ground + 3, z, Block::PURPLE_WOOL.default_state);
        }
    }
    clear_above(sink, x, ground + 5, ground + 8, z);
}

fn place_lighthouse(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let rect = blob_of(plan, x, z, CellKind::Lighthouse);
    let (cx, cz) = rect.center();
    let dx = x - cx;
    let dz = z - cz;
    let cheb = dx.abs().max(dz.abs());
    let manh = dx.abs() + dz.abs();
    let base = (sea - 2).max(sink.floor_min() + 2);
    let gallery = sea.max(ground) + 13;
    let lantern = gallery + 1;
    let cap = lantern + 3;
    for y in base..=cap {
        let taper = if y < gallery - 1 { 2 } else { 1 };
        let in_ring = cheb <= taper && manh <= taper + 1;
        let interior = cheb == 0;
        if y >= lantern {
            if interior {
                sink.put(
                    x,
                    y,
                    z,
                    if y == lantern + 1 {
                        Block::GLOWSTONE.default_state
                    } else {
                        Block::SEA_LANTERN.default_state
                    },
                );
            } else if cheb == 1 {
                sink.put(x, y, z, Block::GLASS.default_state);
            } else if y == lantern && cheb == 2 {
                sink.put(x, y, z, palette.fence);
            }
            continue;
        }
        if y == gallery && cheb == 2 {
            sink.put(x, y, z, palette.fence);
            continue;
        }
        if !in_ring {
            continue;
        }
        if interior {
            if y > sea {
                sink.put(x, y, z, Block::LADDER.default_state);
            }
            continue;
        }
        let band = y.rem_euclid(5);
        sink.put(
            x,
            y,
            z,
            if band == 0 {
                Block::STONE_BRICKS.default_state
            } else if band == 1 {
                Block::SANDSTONE.default_state
            } else if cheb == taper {
                palette.cobble
            } else {
                palette.andesite
            },
        );
    }
    if cheb <= 1 {
        sink.put(x, cap + 1, z, palette.brick_wall);
        sink.put(x, cap + 2, z, Block::LANTERN.default_state);
    }
    if dx == 0 && dz == 0 {
        sink.put(x, cap + 3, z, Block::LANTERN.default_state);
    }
}

fn mill_water_face(lot: &Lot, x: i32, z: i32) -> bool {
    match lot.facing {
        Dir::West => x == lot.rect.max_x,
        Dir::East => x == lot.rect.min_x,
        Dir::North => z == lot.rect.max_z,
        Dir::South => z == lot.rect.min_z,
    }
}

fn place_watermill(
    sink: &mut impl BlockSink,
    _plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    foundation(sink, x, floor, ground, z, palette);
    let r = lot.rect;
    let eaves = floor + lot.kind.wall_h();
    let desert = palette.kind == PaletteKind::Sandstone;
    let timber = lot.kind.timber_frame() && !desert;
    let pitch = roof_pitch(palette);
    let (roof_y, _) = gable_roof_y_pitch(r, x, z, eaves, 1, pitch);
    let plaster = house_plaster(lot, palette);
    let edge = r.on_edge(x, z);
    let front = is_front(lot, x, z);
    let door = front && x == door_x(lot) && z == door_z(lot);
    let (cx, cz) = r.center();
    let axle = mill_water_face(lot, x, z)
        && !r.is_corner(x, z)
        && if matches!(lot.facing, Dir::East | Dir::West) {
            z == cz
        } else {
            x == cx
        };
    if edge {
        sink.put(x, floor, z, palette.cobble);
        sink.put(
            x,
            floor + 1,
            z,
            if desert {
                palette.bricks
            } else {
                palette.foundation((x + z) % 5 == 0)
            },
        );
        for y in floor + 2..=roof_y {
            let stud = match lot.facing {
                Dir::North | Dir::South => (x - r.min_x) % 3 == 0,
                Dir::East | Dir::West => (z - r.min_z) % 3 == 0,
            };
            let b = if desert {
                palette.bricks
            } else if r.is_corner(x, z) || (timber && stud) {
                palette.log
            } else if window_here(lot, x, z, y - floor) && y < eaves {
                Block::GLASS_PANE.default_state
            } else if timber {
                plaster
            } else {
                palette.planks
            };
            sink.put(x, y, z, b);
        }
        if r.is_corner(x, z) {
            for y in floor..=roof_y {
                sink.put(x, y, z, if desert { palette.bricks } else { palette.log });
            }
        }
        if axle {
            sink.put(x, floor + 1, z, palette.stripped);
        }
        if door && !axle {
            interior::place_door(sink, x, floor + 1, z, lot.facing, false);
            sink.put(
                x,
                floor + 3,
                z,
                if desert { palette.bricks } else { palette.log },
            );
        }
    } else {
        clear_above(sink, x, floor + 1, roof_y - 1, z);
        sink.put(x, floor, z, palette.planks);
        interior::furnish_house(sink, lot.kind, r, x, floor, z, roof_y, 1, palette);
    }
    place_roof_pitched(sink, r, x, eaves, z, palette, 1, pitch);
    clear_hill_above_roof(sink, x, roof_y.max(eaves + 1), ground, z, false);
}

fn place_winepress(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    place_house(sink, plan, lot, x, floor, ground, z, palette);
    let r = lot.rect;
    if r.on_edge(x, z) {
        for y in floor - 3..floor {
            sink.put(x, y, z, palette.cobble);
        }
        return;
    }
    let (cx, cz) = r.center();
    sink.put(x, floor - 3, z, palette.cobble);
    sink.put(x, floor - 2, z, Block::AIR.default_state);
    sink.put(x, floor - 1, z, Block::AIR.default_state);
    if x == cx && z == cz {
        sink.put(x, floor, z, Block::OAK_TRAPDOOR.default_state);
        sink.put(x, floor - 2, z, Block::BARREL.default_state);
    } else if (x + z) % 3 == 0 {
        sink.put(x, floor - 2, z, Block::BARREL.default_state);
    }
}

fn place_bridge(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    x: i32,
    ground: i32,
    z: i32,
    sea: i32,
    palette: &Palette,
) {
    let blob = blob_of(plan, x, z, CellKind::Bridge);
    let along_x = blob.width() >= blob.depth();
    let edge = if along_x {
        !matches!(plan.occ.kind(x, z - 1), CellKind::Bridge)
            || !matches!(plan.occ.kind(x, z + 1), CellKind::Bridge)
    } else {
        !matches!(plan.occ.kind(x - 1, z), CellKind::Bridge)
            || !matches!(plan.occ.kind(x + 1, z), CellKind::Bridge)
    };
    let mut deck = sea.max(ground) + 3;
    for dir in Dir::ALL {
        for step in 2..=6 {
            let nx = x + dir.dx() * step;
            let nz = z + dir.dz() * step;
            if plan.heights.is_dry(nx, nz)
                && matches!(
                    plan.occ.kind(nx, nz),
                    CellKind::Road
                        | CellKind::TownGate
                        | CellKind::TownTower
                        | CellKind::Building
                        | CellKind::Green
                )
            {
                deck = deck.max(plan.heights.height(nx, nz) + 1);
            }
        }
    }
    let along = if along_x { x } else { z };
    let pier = along.rem_euclid(7) == 0;
    let foot = (sea - 4).min(ground).max(sink.floor_min() + 2);
    if pier {
        for y in foot..=deck {
            sink.put(
                x,
                y,
                z,
                if y <= sea {
                    palette.cobble
                } else {
                    palette.bricks
                },
            );
        }
    } else {
        let phase = along.rem_euclid(7);
        let mid = phase.min(7 - phase);
        let arch_y = (deck - 3 + mid).min(deck - 1);
        sink.put(x, foot.max(sea - 1), z, palette.cobble);
        if arch_y > sea {
            sink.put(
                x,
                arch_y,
                z,
                stair_state(
                    palette.cobble_stairs,
                    if along_x { Dir::East } else { Dir::South },
                ),
            );
        }
    }
    sink.put(x, deck, z, palette.bricks);
    clear_above(sink, x, deck + 1, deck + 6, z);
    if edge {
        sink.put(x, deck + 1, z, palette.brick_wall);
        if along % 4 == 0 {
            sink.put(x, deck + 2, z, Block::LANTERN.default_state);
        }
    }
}

fn place_town_hall(
    sink: &mut impl BlockSink,
    plan: &TownPlan,
    lot: &Lot,
    x: i32,
    floor: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    place_house(sink, plan, lot, x, floor, ground, z, palette);
    let r = lot.rect;
    let tower = x >= r.max_x - 2 && z <= r.min_z + 2;
    if !tower {
        return;
    }
    let top = floor + 22;
    for y in floor + lot.kind.wall_h()..=top {
        sink.put(
            x,
            y,
            z,
            if r.is_corner(x, z) {
                palette.log
            } else if y == floor + 18 && (x + z) % 2 == 0 {
                Block::YELLOW_TERRACOTTA.default_state
            } else if y == floor + 18 {
                Block::BLACK_WOOL.default_state
            } else {
                palette.bricks
            },
        );
    }
    if r.is_corner(x, z) {
        sink.put(x, top + 1, z, palette.brick_wall);
        sink.put(x, top + 2, z, Block::LANTERN.default_state);
    } else if x == r.max_x - 1 && z == r.min_z + 1 {
        sink.put(x, top + 1, z, Block::GOLD_BLOCK.default_state);
    }
}

fn place_stall(
    sink: &mut impl BlockSink,
    lot: &Lot,
    x: i32,
    ground: i32,
    z: i32,
    palette: &Palette,
) {
    let r = lot.rect;
    sink.put(x, ground, z, palette.planks);
    let dye = match lot.id % 4 {
        0 => Block::RED_WOOL.default_state,
        1 => Block::YELLOW_WOOL.default_state,
        2 => Block::BLUE_WOOL.default_state,
        _ => Block::GREEN_WOOL.default_state,
    };
    if r.is_corner(x, z) {
        sink.put(x, ground + 1, z, palette.fence);
        sink.put(x, ground + 2, z, palette.fence);
    } else if r.on_edge(x, z) {
        sink.put(x, ground + 1, z, palette.fence);
    } else {
        let mix = (x.wrapping_mul(5) + z.wrapping_mul(11) + lot.id as i32).unsigned_abs();
        sink.put(
            x,
            ground + 1,
            z,
            match mix % 5 {
                0 => Block::BARREL.default_state,
                1 => Block::HAY_BLOCK.default_state,
                2 => Block::COMPOSTER.default_state,
                3 => Block::CHEST.default_state,
                _ => palette.planks,
            },
        );
    }
    sink.put(x, ground + 3, z, dye);
}

fn is_front(lot: &Lot, x: i32, z: i32) -> bool {
    match lot.facing {
        Dir::North => z == lot.rect.min_z,
        Dir::South => z == lot.rect.max_z,
        Dir::West => x == lot.rect.min_x,
        Dir::East => x == lot.rect.max_x,
    }
}

/// Offline volume used by the renderer.
pub struct VolumeSink {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub sx: i32,
    pub sy: i32,
    pub sz: i32,
    pub voxels: Vec<Option<pumpkin_data::BlockStateId>>,
}

impl VolumeSink {
    /// Empty volume covering `plan` plus a vertical band around the surface.
    #[must_use]
    pub fn for_plan(plan: &TownPlan, y_pad: i32) -> Self {
        let (lo, hi) = plan.heights.range(
            plan.bounds.min_x,
            plan.bounds.min_z,
            plan.bounds.max_x,
            plan.bounds.max_z,
        );
        Self::for_bounds(
            plan.bounds.min_x,
            plan.bounds.min_z,
            plan.bounds.max_x,
            plan.bounds.max_z,
            lo.min(plan.heights.sea_level) - 12,
            hi + 48 + y_pad,
        )
    }

    /// Empty volume covering an arbitrary box.
    #[must_use]
    pub fn for_bounds(
        min_x: i32,
        min_z: i32,
        max_x: i32,
        max_z: i32,
        min_y: i32,
        max_y: i32,
    ) -> Self {
        let sx = max_x - min_x + 1;
        let sz = max_z - min_z + 1;
        let sy = max_y - min_y + 1;
        let n = (sx * sy * sz).max(0) as usize;
        Self {
            min_x,
            min_y,
            min_z,
            sx,
            sy,
            sz,
            voxels: vec![None; n],
        }
    }

    fn idx(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let lx = x - self.min_x;
        let ly = y - self.min_y;
        let lz = z - self.min_z;
        if lx < 0 || ly < 0 || lz < 0 || lx >= self.sx || ly >= self.sy || lz >= self.sz {
            return None;
        }
        Some(((ly * self.sz + lz) * self.sx + lx) as usize)
    }

    /// Block at `(x,y,z)` if present.
    #[must_use]
    pub fn get(&self, x: i32, y: i32, z: i32) -> Option<&'static BlockState> {
        self.idx(x, y, z)
            .and_then(|i| self.voxels[i])
            .map(BlockState::from_id)
    }

    /// Highest non-air block in the column.
    #[must_use]
    pub fn top(&self, x: i32, z: i32) -> Option<(i32, &'static BlockState)> {
        for y in (self.min_y..self.min_y + self.sy).rev() {
            if let Some(state) = self.get(x, y, z)
                && !state.is_air()
            {
                return Some((y, state));
            }
        }
        None
    }
}

impl BlockSink for VolumeSink {
    fn put(&mut self, x: i32, y: i32, z: i32, state: &BlockState) {
        if let Some(i) = self.idx(x, y, z) {
            self.voxels[i] = Some(state.id);
        }
    }

    fn floor_min(&self) -> i32 {
        self.min_y
    }

    fn get(&self, x: i32, y: i32, z: i32) -> Option<&'static BlockState> {
        self.idx(x, y, z)
            .and_then(|i| self.voxels[i])
            .map(BlockState::from_id)
    }
}

/// Stamps one WFC lot onto a sloped height function for tests and renders.
#[must_use]
pub fn stamp_wfc_preview(
    lot: &Lot,
    palette: &Palette,
    height_at: impl Fn(i32, i32) -> i32,
) -> VolumeSink {
    let r = lot.rect.inflate(4);
    let mut lo = i32::MAX;
    let mut hi = i32::MIN;
    for z in r.min_z..=r.max_z {
        for x in r.min_x..=r.max_x {
            let h = height_at(x, z);
            lo = lo.min(h);
            hi = hi.max(h);
        }
    }
    let stilt = palette.kind.is_stilt();
    let sea = 63;
    let min_y = if stilt { sea - 24 } else { lo - 16 };
    let mut volume = VolumeSink::for_bounds(r.min_x, r.min_z, r.max_x, r.max_z, min_y, hi + 40);
    for z in r.min_z..=r.max_z {
        for x in r.min_x..=r.max_x {
            let surface = if stilt { sea - 5 } else { height_at(x, z) };
            let ground = surface - 1;
            let bottom = (ground - 10).max(volume.min_y);
            for y in bottom..=ground {
                let block = if stilt {
                    if y == ground {
                        Block::MUD.default_state
                    } else {
                        Block::PACKED_MUD.default_state
                    }
                } else if y == ground {
                    palette.grass
                } else if ground - y >= 3 {
                    palette.andesite
                } else {
                    Block::DIRT.default_state
                };
                volume.put(x, y, z, block);
            }
            if stilt {
                for y in ground + 1..=sea {
                    volume.put(x, y, z, Block::WATER.default_state);
                }
            }
        }
    }
    for z in lot.rect.min_z..=lot.rect.max_z {
        for x in lot.rect.min_x..=lot.rect.max_x {
            let ground = if stilt { sea - 6 } else { height_at(x, z) - 1 };
            let floor = if stilt {
                sea + STILT_FLOOR_ABOVE_SEA
            } else {
                let (cx, cz) = lot.rect.center();
                contour_terrace(height_at(cx, cz).max(64))
            };
            place_house_in(&mut volume, None, lot, x, floor, ground, z, palette);
        }
    }
    volume
}

/// Fills terrain from the plan height grid, then stamps the town.
#[must_use]
pub fn fill_volume(plan: &TownPlan) -> VolumeSink {
    let mut volume = VolumeSink::for_plan(plan, 16);
    let palette = Palette::new(plan.palette);
    let sea = plan.heights.sea_level;
    for z in plan.bounds.min_z..=plan.bounds.max_z {
        for x in plan.bounds.min_x..=plan.bounds.max_x {
            let surface = plan.heights.height(x, z);
            let ground = surface - 1;
            let kind = plan.occ.kind(x, z);
            let mut bottom = ground - 3;
            for dir in Dir::ALL {
                let nh = plan.heights.height(x + dir.dx(), z + dir.dz());
                if nh < surface - 2 {
                    bottom = bottom.min(nh - 1);
                }
            }
            bottom = bottom.max(ground - 28).max(volume.min_y);
            let raise = occupy_raises(kind) && !stilt_keeps_water(plan, kind);
            let marsh = plan.palette.is_stilt() && ground < sea;
            for y in bottom..=ground {
                let dy = ground - y;
                let block = if marsh {
                    if dy == 0 {
                        Block::MUD.default_state
                    } else {
                        Block::PACKED_MUD.default_state
                    }
                } else if dy == 0 && (raise || ground > sea) {
                    palette.grass
                } else if dy >= 3 {
                    palette.andesite
                } else {
                    Block::DIRT.default_state
                };
                volume.put(x, y, z, block);
            }
            if !raise && ground < sea {
                for y in ground + 1..=sea {
                    volume.put(x, y, z, Block::WATER.default_state);
                }
            }
            stamp_column(&mut volume, plan, x, z, surface, None);
        }
    }
    seal_split_level_gables(&mut volume, plan);
    volume
}

pub(crate) fn seal_split_level_gables(volume: &mut VolumeSink, plan: &TownPlan) {
    let palette = Palette::new(plan.palette);
    if palette.kind.is_stilt() {
        return;
    }
    let log = palette.log;
    for lot in &plan.lots {
        for z in lot.rect.min_z..=lot.rect.max_z {
            for x in lot.rect.min_x..=lot.rect.max_x {
                if !lot.rect.on_edge(x, z) {
                    continue;
                }
                let Some((top, _)) = volume.top(x, z) else {
                    continue;
                };
                for y in (top - 24).max(volume.min_y) + 1..top {
                    let here_air = volume
                        .get(x, y, z)
                        .is_none_or(pumpkin_data::BlockState::is_air);
                    let below_solid = volume.get(x, y - 1, z).is_some_and(|s| !s.is_air());
                    let above_solid = volume.get(x, y + 1, z).is_some_and(|s| !s.is_air());
                    if here_air && below_solid && above_solid {
                        volume.put(x, y, z, log);
                    }
                }
            }
        }
    }
}

/// Cut/fill and open-ground grade check against the planner height field.
#[derive(Clone, Debug, Default)]
pub struct GradeReport {
    pub open_ground: usize,
    pub open_ground_changed: usize,
    pub max_lot_cut: i32,
    pub max_lot_fill: i32,
    pub lots_over_cut_fill: usize,
    pub lots_over_relief: usize,
    pub wall_cells: usize,
    pub wall_changed: usize,
    pub max_wall_cut: i32,
    pub max_wall_fill: i32,
    pub road_cells: usize,
    pub road_off_by_2: usize,
    pub worst_lot: String,
}

impl GradeReport {
    /// Share of open-ground columns moved by 2+ blocks, 0..=100.
    #[must_use]
    pub fn open_ground_changed_pct(&self) -> i32 {
        self.open_ground_changed
            .checked_mul(100)
            .and_then(|n| n.checked_div(self.open_ground))
            .unwrap_or(0) as i32
    }

    /// Share of wall columns whose walk/top sits 2+ off grade.
    #[must_use]
    pub fn wall_changed_pct(&self) -> i32 {
        self.wall_changed
            .checked_mul(100)
            .and_then(|n| n.checked_div(self.wall_cells))
            .unwrap_or(0) as i32
    }

    /// Share of road columns whose surface sits 2+ off grade.
    #[must_use]
    pub fn road_off_by_2_pct(&self) -> i32 {
        self.road_off_by_2
            .checked_mul(100)
            .and_then(|n| n.checked_div(self.road_cells))
            .unwrap_or(0) as i32
    }

    /// One-line report for artifacts and tests.
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "open-ground changed 2+ {}% ({}/{})\nmax lot cut {} fill {} over-limit lots {}\nlots over {} relief {}\nwall cut/fill max {}/{} changed 2+ {}%\nroad off-by-2 {}%\n",
            self.open_ground_changed_pct(),
            self.open_ground_changed,
            self.open_ground,
            self.max_lot_cut,
            self.max_lot_fill,
            self.lots_over_cut_fill,
            MAX_LOT_RELIEF,
            self.lots_over_relief,
            self.max_wall_cut,
            self.max_wall_fill,
            self.wall_changed_pct(),
            self.road_off_by_2_pct(),
        )
    }
}

fn is_open_ground(kind: CellKind) -> bool {
    matches!(kind, CellKind::Empty | CellKind::Green | CellKind::Pasture)
}

fn grade_ground_y(volume: &VolumeSink, x: i32, z: i32) -> Option<i32> {
    let (mut y, _) = volume.top(x, z)?;
    while y > volume.min_y {
        let Some(state) = volume.get(x, y, z) else {
            break;
        };
        let id = Block::from_state_id(state.id).id;
        if state.is_air() || is_vanilla_tree_part(id) {
            y -= 1;
            continue;
        }
        return Some(y);
    }
    None
}

fn is_natural_ground_block(id: pumpkin_data::BlockId) -> bool {
    id == Block::DIRT.id
        || id == Block::GRASS_BLOCK.id
        || id == Block::COARSE_DIRT.id
        || id == Block::PODZOL.id
        || id == Block::ROOTED_DIRT.id
        || id == Block::MUD.id
        || id == Block::PACKED_MUD.id
        || id == Block::SAND.id
        || id == Block::RED_SAND.id
        || id == Block::GRAVEL.id
        || id == Block::CLAY.id
        || id == Block::SANDSTONE.id
        || id == Block::STONE.id
        || id == Block::GRANITE.id
        || id == Block::DIORITE.id
        || id == Block::DEEPSLATE.id
        || id == Block::TUFF.id
        || id == Block::MOSS_BLOCK.id
        || id == Block::SNOW_BLOCK.id
        || id == Block::MANGROVE_ROOTS.id
        || id == Block::MUDDY_MANGROVE_ROOTS.id
}

/// Lowest wall masonry sitting on remaining dirt, not the merlon.
fn stamped_wall_foot(volume: &VolumeSink, x: i32, z: i32) -> Option<i32> {
    let (mut y, _) = volume.top(x, z)?;
    while y > volume.min_y {
        let Some(state) = volume.get(x, y, z) else {
            break;
        };
        if state.is_air() || !state.is_solid() {
            y -= 1;
            continue;
        }
        let id = Block::from_state_id(state.id).id;
        if is_natural_ground_block(id) {
            return Some(y + 1);
        }
        y -= 1;
    }
    None
}

fn is_living_floor_block(id: pumpkin_data::BlockId) -> bool {
    id == Block::OAK_PLANKS.id
        || id == Block::SPRUCE_PLANKS.id
        || id == Block::BIRCH_PLANKS.id
        || id == Block::JUNGLE_PLANKS.id
        || id == Block::ACACIA_PLANKS.id
        || id == Block::DARK_OAK_PLANKS.id
        || id == Block::MANGROVE_PLANKS.id
        || id == Block::CHERRY_PLANKS.id
        || id == Block::BAMBOO_PLANKS.id
        || id == Block::COBBLESTONE.id
        || id == Block::MOSSY_COBBLESTONE.id
        || id == Block::STONE_BRICKS.id
        || id == Block::SANDSTONE.id
        || id == Block::SMOOTH_SANDSTONE.id
        || id == Block::CUT_SANDSTONE.id
        || id == Block::BRICKS.id
        || id == Block::MUD_BRICKS.id
        || id == Block::PACKED_MUD.id
        || id == Block::GRASS_BLOCK.id
        || id == Block::DIRT.id
        || id == Block::DIRT_PATH.id
        || id == Block::GRAVEL.id
        || id == Block::OAK_LOG.id
        || id == Block::SPRUCE_LOG.id
        || id == Block::MANGROVE_LOG.id
        || id == Block::DARK_OAK_LOG.id
}

fn stamped_interior_y(volume: &VolumeSink, x: i32, z: i32, hint: i32) -> Option<i32> {
    let lo = (hint - MAX_CUT).max(volume.min_y);
    let hi = (hint + MAX_CUT_FILL - 1).min(volume.min_y + volume.sy - 3);
    for y in lo..=hi {
        let Some(here) = volume.get(x, y, z) else {
            continue;
        };
        let id = Block::from_state_id(here.id).id;
        if !is_living_floor_block(id) {
            continue;
        }
        let above_open = volume.get(x, y + 1, z).is_none_or(|above| {
            above.is_air() || !above.is_full_cube() || {
                let aid = Block::from_state_id(above.id).id;
                !is_living_floor_block(aid)
            }
        });
        if above_open {
            return Some(y);
        }
    }
    None
}

fn is_wall_kind(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::TownWall
            | CellKind::TownTower
            | CellKind::TownGate
            | CellKind::CastleWall
            | CellKind::CastleInnerWall
            | CellKind::CastleTower
            | CellKind::CastleGate
            | CellKind::Palisade
            | CellKind::PalisadeWalk
            | CellKind::PalisadeGate
    )
}

/// Compares stamped tops to the real noise surface, not the step-8 planner grid.
#[must_use]
pub fn grade_report(plan: &TownPlan, volume: &VolumeSink) -> GradeReport {
    let world_gen = crate::height::world_gen_for(plan.seed);
    let mut sampler = match world_gen.as_deref() {
        Some(pumpkin_world::generation::generator::WorldGenerator::Noise(vanilla)) => {
            Some(vanilla.surface_height_sampler())
        }
        _ => None,
    };
    let mut report = GradeReport::default();
    let min_x = plan.bounds.min_x.max(volume.min_x);
    let max_x = plan.bounds.max_x.min(volume.min_x + volume.sx - 1);
    let min_z = plan.bounds.min_z.max(volume.min_z);
    let max_z = plan.bounds.max_z.min(volume.min_z + volume.sz - 1);
    for z in min_z..=max_z {
        for x in min_x..=max_x {
            let kind = plan.occ.kind(x, z);
            let interp = plan.heights.height(x, z) - 1;
            let natural = sampler
                .as_mut()
                .map_or(interp, |s| s.estimate_height(x, z) - 1);
            let stamped = if is_open_ground(kind) {
                grade_ground_y(volume, x, z).unwrap_or(natural)
            } else {
                volume.top(x, z).map_or(natural, |(y, _)| y)
            };
            let delta = (stamped - natural).abs();
            if is_open_ground(kind) && plan.town.contains(x, z) && natural >= plan.heights.sea_level
            {
                report.open_ground += 1;
                if delta >= 2 {
                    report.open_ground_changed += 1;
                }
            }
            if is_wall_kind(kind) {
                report.wall_cells += 1;
                let wall_floor = stamped_wall_foot(volume, x, z).unwrap_or(natural);
                let cut = (natural - wall_floor).max(0);
                let fill = (wall_floor - natural).max(0);
                report.max_wall_cut = report.max_wall_cut.max(cut);
                report.max_wall_fill = report.max_wall_fill.max(fill);
                if cut.max(fill) >= 2 {
                    report.wall_changed += 1;
                }
            }
            if kind.is_road_surface() && kind != CellKind::Boardwalk {
                report.road_cells += 1;
                if delta >= 2 {
                    report.road_off_by_2 += 1;
                }
            }
        }
    }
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
        if plan.heights.rect_relief(lot.rect) > MAX_LOT_RELIEF && !wet_stilt {
            report.lots_over_relief += 1;
        }
        let mut cut = 0;
        let mut fill = 0;
        let mut any = false;
        let mut worst = String::new();
        for z in lot.rect.min_z..=lot.rect.max_z {
            for x in lot.rect.min_x..=lot.rect.max_x {
                let interp = plan.heights.height(x, z) - 1;
                if wet_stilt {
                    continue;
                }
                if lot.rect.on_edge(x, z) {
                    continue;
                }
                let natural = sampler
                    .as_mut()
                    .map_or(interp, |s| s.estimate_height(x, z) - 1);
                if plan.palette.is_stilt() && natural < plan.heights.sea_level {
                    continue;
                }
                any = true;
                let hint = live_terrace_floor(natural);
                let floor = stamped_interior_y(volume, x, z, hint).unwrap_or(hint);
                let col_cut = (natural - floor).max(0);
                let col_fill = (floor - natural).max(0);
                if col_fill > fill {
                    worst = format!(
                        "{:?} col={x},{z} floor={floor} sampler={natural} interp={interp}",
                        lot.kind
                    );
                }
                cut = cut.max(col_cut);
                fill = fill.max(col_fill);
            }
        }
        if !any {
            continue;
        }
        if fill > report.max_lot_fill {
            report.worst_lot = worst;
        }
        report.max_lot_cut = report.max_lot_cut.max(cut);
        report.max_lot_fill = report.max_lot_fill.max(fill);
        if cut > MAX_CUT_FILL || fill > MAX_CUT_FILL {
            report.lots_over_cut_fill += 1;
        }
    }
    report
}

/// Walk and lighting report for a mountain-fortress mine.
#[derive(Clone, Debug)]
pub struct FortressMineWalk {
    pub cells: usize,
    pub reachable: usize,
    pub unreachable: usize,
    pub lights: usize,
    pub dark: usize,
}

impl FortressMineWalk {
    /// Tunnels are connected from the adit and lit.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.cells > 0 && self.unreachable == 0 && self.dark == 0 && self.lights >= 4
    }
}

fn mine_column_floor(volume: &VolumeSink, x: i32, z: i32, hint: i32) -> Option<i32> {
    let floor = volume.get(x, hint, z)?;
    if floor.is_air() || !floor.is_solid() {
        return None;
    }
    (mine_passable(volume.get(x, hint + 1, z)) && mine_passable(volume.get(x, hint + 2, z)))
        .then_some(hint)
}

/// Adit-to-end walk through carved tunnels, plus torch/lantern coverage.
#[must_use]
pub fn check_fortress_mine(plan: &TownPlan, volume: &VolumeSink) -> Option<FortressMineWalk> {
    let scene = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == crate::scenes::SceneKind::MountainFortress)?;
    let layout =
        crate::fortress::layout_for_plan(plan, scene.rect.center().0, scene.rect.center().1)?;
    let hint = layout.tunnel_y;
    let mut cells: HashSet<(i32, i32)> = HashSet::new();
    for &(x, z) in &layout.tunnel {
        cells.insert((x, z));
    }
    let mut floor_at = HashMap::new();
    let mut walkable = HashSet::new();
    for &(x, z) in &cells {
        if let Some(y) = mine_column_floor(volume, x, z, hint) {
            floor_at.insert((x, z), y);
            walkable.insert((x, z));
        }
    }
    let start = layout.adit.center();
    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    let start_cell = if walkable.contains(&start) {
        Some(start)
    } else {
        walkable
            .iter()
            .copied()
            .find(|&(x, z)| layout.adit.contains(x, z))
    };
    if let Some(cell) = start_cell {
        seen.insert(cell);
        queue.push_back(cell);
    }
    while let Some((x, z)) = queue.pop_front() {
        let Some(&y) = floor_at.get(&(x, z)) else {
            continue;
        };
        for dir in Dir::ALL {
            let n = (x + dir.dx(), z + dir.dz());
            let Some(&ny) = floor_at.get(&n) else {
                continue;
            };
            if (ny - y).abs() <= 1 && walkable.contains(&n) && seen.insert(n) {
                queue.push_back(n);
            }
        }
    }
    let mut lights = Vec::new();
    for &(x, z) in &cells {
        for y in hint - 2..=hint + 5 {
            if let Some(state) = volume.get(x, y, z)
                && is_light_source(state)
            {
                lights.push((x, y, z));
            }
        }
    }
    let mut dark = 0;
    for &(x, z) in &walkable {
        let lit = lights
            .iter()
            .any(|&(lx, _, lz)| (x - lx).abs().max((z - lz).abs()) <= 7);
        if !lit {
            dark += 1;
        }
    }
    Some(FortressMineWalk {
        cells: walkable.len(),
        reachable: seen.len(),
        unreachable: walkable.len().saturating_sub(seen.len()),
        lights: lights.len(),
        dark,
    })
}

/// Bailey surface heights, paved vs grass, and terrace step counts.
#[derive(Clone, Debug)]
pub struct FortressCourtHeights {
    pub cells: usize,
    pub paved: usize,
    pub natural: usize,
    pub y_min: i32,
    pub y_max: i32,
    pub unique: usize,
    pub steps_1: usize,
    pub steps_2: usize,
    pub steps_gt2: usize,
    pub hist: BTreeMap<i32, usize>,
}

impl FortressCourtHeights {
    /// One-line report plus `y=count` histogram.
    #[must_use]
    pub fn render(&self) -> String {
        let mut line = format!(
            "court_cells={} paved={} natural={} y={}..{} unique={} steps_1={} steps_2={} steps_gt2={}\n",
            self.cells,
            self.paved,
            self.natural,
            self.y_min,
            self.y_max,
            self.unique,
            self.steps_1,
            self.steps_2,
            self.steps_gt2
        );
        line.push_str("hist");
        for (y, n) in &self.hist {
            line.push(' ');
            line.push_str(&y.to_string());
            line.push('=');
            line.push_str(&n.to_string());
        }
        line.push('\n');
        line
    }
}

/// Court surface Y, paved-lane counts and 4-neighbour terrace steps.
#[must_use]
pub fn fortress_court_heights(
    plan: &TownPlan,
    volume: &VolumeSink,
) -> Option<FortressCourtHeights> {
    let scene = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == crate::scenes::SceneKind::MountainFortress)?;
    let mut hist = BTreeMap::new();
    let mut paved = 0;
    let mut natural = 0;
    let mut steps_1 = 0;
    let mut steps_2 = 0;
    let mut steps_gt2 = 0;
    let mut cells = 0;
    let bailey = |x: i32, z: i32| {
        matches!(
            plan.occ.kind(x, z),
            CellKind::FortressCourt | CellKind::Green
        )
    };
    for z in scene.rect.min_z..=scene.rect.max_z {
        for x in scene.rect.min_x..=scene.rect.max_x {
            if !bailey(x, z) {
                continue;
            }
            let y = plan.heights.height(x, z);
            cells += 1;
            *hist.entry(y).or_insert(0) += 1;
            if let Some(state) = volume.get(x, y, z)
                && let Some(is_paved) = court_surface_kind(state)
            {
                if is_paved {
                    paved += 1;
                } else {
                    natural += 1;
                }
            }
            for dir in [Dir::East, Dir::South] {
                let nx = x + dir.dx();
                let nz = z + dir.dz();
                if !bailey(nx, nz) {
                    continue;
                }
                let step = (y - plan.heights.height(nx, nz)).abs();
                match step {
                    0 => {}
                    1 => steps_1 += 1,
                    2 => steps_2 += 1,
                    _ => steps_gt2 += 1,
                }
            }
        }
    }
    if cells == 0 {
        return None;
    }
    let y_min = hist.keys().copied().min().unwrap_or(0);
    let y_max = hist.keys().copied().max().unwrap_or(0);
    let unique = hist.len();
    Some(FortressCourtHeights {
        cells,
        paved,
        natural,
        y_min,
        y_max,
        unique,
        steps_1,
        steps_2,
        steps_gt2,
        hist,
    })
}

/// Bailey terraces stay 1–2 blocks and curtain/tower feet sit on terrain.
pub fn check_fortress_terrain(plan: &TownPlan, volume: &VolumeSink) -> Result<(), String> {
    let scene = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == crate::scenes::SceneKind::MountainFortress)
        .ok_or_else(|| "no mountain fortress scene".to_owned())?;
    let mut floating = Vec::new();
    for z in scene.rect.min_z..=scene.rect.max_z {
        for x in scene.rect.min_x..=scene.rect.max_x {
            let kind = plan.occ.kind(x, z);
            let h = plan.heights.height(x, z);
            if matches!(
                kind,
                CellKind::FortressWall
                    | CellKind::FortressTower
                    | CellKind::FortressGate
                    | CellKind::FortressBarbican
                    | CellKind::FortressKeep
            ) {
                let perimeter = Dir::ALL
                    .iter()
                    .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != kind);
                if !perimeter {
                    continue;
                }
                let seated = (h - 2..=h + 1).any(|y| {
                    volume
                        .get(x, y, z)
                        .is_some_and(|state| !state.is_air() && state.is_solid())
                });
                if !seated {
                    floating.push((x, z, kind, h));
                }
            }
        }
    }
    let (lo, hi) = plan.heights.range(
        scene.rect.min_x,
        scene.rect.min_z,
        scene.rect.max_x,
        scene.rect.max_z,
    );
    if let Some(report) = fortress_court_heights(plan, volume) {
        if hi - lo >= 8 && report.unique <= 2 {
            return Err(format!(
                "bailey court is flattened to {} Y bands on a {}-block ridge",
                report.unique,
                hi - lo
            ));
        }
        if report.cells >= 16 && report.paved > report.natural {
            return Err(format!(
                "bailey court is paved instead of grass lanes paved={} natural={}",
                report.paved, report.natural
            ));
        }
        if report.cells >= 16 && report.paved < 16 {
            return Err(format!(
                "bailey is missing paved lanes paved={}",
                report.paved
            ));
        }
        if report.steps_gt2 > report.steps_1 + report.steps_2 {
            return Err(format!(
                "bailey has more >2-block shelves than 1-2 terraces steps_1={} steps_2={} steps_gt2={}",
                report.steps_1, report.steps_2, report.steps_gt2
            ));
        }
    }
    if !floating.is_empty() {
        let sample: Vec<_> = floating
            .iter()
            .take(8)
            .map(|(x, z, kind, h)| format!("{kind:?}@{x},{z} h={h}"))
            .collect();
        return Err(format!(
            "{} wall/tower columns do not sit on terrain: {}",
            floating.len(),
            sample.join("; ")
        ));
    }
    Ok(())
}

/// One intended town block. Repair bots can diff this against the live world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlannedBlock {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    /// Vanilla [`BlockStateId`] as `u16`.
    pub state: u16,
}

impl PlannedBlock {
    /// Resolves the vanilla block state.
    #[must_use]
    pub fn block_state(self) -> &'static BlockState {
        BlockStateId::new_or_air(self.state).to_state()
    }
}

struct CollectingSink {
    min_y: i32,
    blocks: BTreeMap<(i32, i32, i32), u16>,
}

impl BlockSink for CollectingSink {
    fn put(&mut self, x: i32, y: i32, z: i32, state: &BlockState) {
        self.blocks.insert((x, y, z), state.id.as_u16());
    }

    fn floor_min(&self) -> i32 {
        self.min_y
    }
}

impl CollectingSink {
    fn new(min_y: i32) -> Self {
        Self {
            min_y,
            blocks: BTreeMap::new(),
        }
    }

    fn into_blocks(self) -> Vec<PlannedBlock> {
        self.blocks
            .into_iter()
            .map(|((x, y, z), state)| PlannedBlock { x, y, z, state })
            .collect()
    }
}

fn planned_surface(plan: &TownPlan, x: i32, z: i32) -> i32 {
    plan.heights.height(x, z)
}

/// Intended town blocks for one column, from the plan height field (no chunk gen).
#[must_use]
pub fn planned_column(plan: &TownPlan, x: i32, z: i32) -> Vec<PlannedBlock> {
    if column_kind(plan, x, z) == CellKind::Empty {
        return Vec::new();
    }
    let mut sink = CollectingSink::new(plan.heights.sea_level - 16);
    stamp_column(&mut sink, plan, x, z, planned_surface(plan, x, z), None);
    sink.into_blocks()
}

/// Intended block at `(x, y, z)`, or `None` if the plan does not write that cell.
#[must_use]
pub fn planned_block(plan: &TownPlan, x: i32, y: i32, z: i32) -> Option<PlannedBlock> {
    planned_column(plan, x, z)
        .into_iter()
        .find(|block| block.y == y)
}

/// Intended town blocks inside `bounds` (inclusive). No chunk generation.
#[must_use]
pub fn planned_blocks_in(plan: &TownPlan, bounds: crate::geom::Rect) -> Vec<PlannedBlock> {
    let mut sink = CollectingSink::new(plan.heights.sea_level - 16);
    let min_x = bounds.min_x.max(plan.bounds.min_x);
    let max_x = bounds.max_x.min(plan.bounds.max_x);
    let min_z = bounds.min_z.max(plan.bounds.min_z);
    let max_z = bounds.max_z.min(plan.bounds.max_z);
    if min_x > max_x || min_z > max_z {
        return Vec::new();
    }
    for z in min_z..=max_z {
        for x in min_x..=max_x {
            if plan.occ.kind(x, z) == CellKind::Empty {
                continue;
            }
            stamp_column(&mut sink, plan, x, z, planned_surface(plan, x, z), None);
        }
    }
    sink.into_blocks()
}

/// Intended blocks of civilian lot `lot_id`.
#[must_use]
pub fn planned_building_blocks(plan: &TownPlan, lot_id: u16) -> Vec<PlannedBlock> {
    let Some(lot) = plan.lots.iter().find(|lot| lot.id == lot_id) else {
        return Vec::new();
    };
    planned_blocks_in(plan, lot.rect)
}

/// Intended block at world `(x, y, z)` for `seed`. Builds the cell plan from
/// noise heights if needed; never generates chunks.
#[must_use]
pub fn planned_block_at(seed: u64, x: i32, y: i32, z: i32) -> Option<PlannedBlock> {
    crate::plan::plan_at(seed, x, z)?.planned_block(x, y, z)
}

/// Intended town column at world `(x, z)` for `seed`.
#[must_use]
pub fn planned_column_at(seed: u64, x: i32, z: i32) -> Vec<PlannedBlock> {
    crate::plan::plan_at(seed, x, z)
        .map(|plan| plan.planned_column(x, z))
        .unwrap_or_default()
}

/// Intended blocks inside `bounds` for the town cell that contains the rect.
#[must_use]
pub fn planned_blocks_in_at(seed: u64, bounds: crate::geom::Rect) -> Vec<PlannedBlock> {
    let (cx, cz) = bounds.center();
    crate::plan::plan_at(seed, cx, cz)
        .map(|plan| plan.planned_blocks_in(bounds))
        .unwrap_or_default()
}

/// Intended blocks of civilian lot `lot_id` in `(seed, cell)`.
#[must_use]
pub fn planned_building_blocks_for(
    seed: u64,
    cell_x: i32,
    cell_z: i32,
    lot_id: u16,
) -> Vec<PlannedBlock> {
    crate::plan::plan_from_cache(seed, cell_x, cell_z)
        .map(|plan| plan.planned_building_blocks(lot_id))
        .unwrap_or_default()
}

impl TownPlan {
    /// Intended block at `(x, y, z)`, deterministically from this plan. No chunk gen.
    #[must_use]
    pub fn planned_block(&self, x: i32, y: i32, z: i32) -> Option<PlannedBlock> {
        planned_block(self, x, y, z)
    }

    /// Intended block at a world position.
    #[must_use]
    pub fn planned_at(&self, pos: BlockPos) -> Option<PlannedBlock> {
        self.planned_block(pos.0.x, pos.0.y, pos.0.z)
    }

    /// Intended town blocks in one column.
    #[must_use]
    pub fn planned_column(&self, x: i32, z: i32) -> Vec<PlannedBlock> {
        planned_column(self, x, z)
    }

    /// Intended town blocks in an inclusive XZ rectangle.
    #[must_use]
    pub fn planned_blocks_in(&self, bounds: crate::geom::Rect) -> Vec<PlannedBlock> {
        planned_blocks_in(self, bounds)
    }

    /// Intended blocks of a civilian lot. Iterate to repair one building.
    #[must_use]
    pub fn planned_building_blocks(&self, lot_id: u16) -> Vec<PlannedBlock> {
        planned_building_blocks(self, lot_id)
    }

    /// Intended blocks of the keep (castle core).
    #[must_use]
    pub fn planned_keep_blocks(&self) -> Vec<PlannedBlock> {
        planned_blocks_in(self, self.castle.keep)
    }
}

#[cfg(test)]
mod roof_tests {
    use super::*;
    use crate::castle::TowerShape;

    #[test]
    fn spire_faces_are_equal_height() {
        let spec = TowerSpec {
            cx: 0,
            cz: 0,
            radius: 10,
            height: 24,
            shape: TowerShape::Square,
            roof: RoofKind::Spire,
            inner: true,
        };
        let top = 80;
        let (cardinal, _) = mass_roof_y(spec, 10, 0, top);
        let (corner, _) = mass_roof_y(spec, 10, 10, top);
        let (mid_card, _) = mass_roof_y(spec, 5, 0, top);
        let (mid_diag, _) = mass_roof_y(spec, 5, 5, top);
        let (apex, _) = mass_roof_y(spec, 0, 0, top);
        assert_eq!(cardinal, corner, "eaves must match on every face");
        assert_eq!(mid_card, mid_diag, "equal rings must sit at equal height");
        assert!(apex > cardinal, "apex should rise above the eaves");
    }

    fn block_tag(state: &BlockState) -> &'static str {
        let name = Block::from_state_id(state.id).name;
        if name.contains("dark_oak_stairs") {
            "dStair"
        } else if name.contains("dark_oak") {
            "dOak"
        } else if name.contains("oak_stairs") {
            "oStair"
        } else if name.contains("lantern") {
            "lantern"
        } else if name.contains("brick") {
            "brick"
        } else if name.contains("cobble") {
            "cobble"
        } else if name.contains("andesite") || name.contains("tuff") {
            "stone"
        } else if name.contains("plank") {
            "plank"
        } else if name.contains("banner") {
            "banner"
        } else if name.contains("wall") {
            "wall"
        } else {
            name
        }
    }

    fn roof_structure_y(blocks: &[PlannedBlock], x: i32, z: i32) -> Option<(i32, &'static str)> {
        let mut best: Option<(i32, &'static str)> = None;
        for block in blocks {
            if block.x != x || block.z != z {
                continue;
            }
            let state = block.block_state();
            if state.is_air() {
                continue;
            }
            let tag = block_tag(state);
            if matches!(tag, "lantern" | "banner" | "wall") {
                continue;
            }
            if best.is_none_or(|(y, _)| block.y > y) {
                best = Some((block.y, tag));
            }
        }
        best
    }

    #[test]
    #[allow(clippy::print_stdout, clippy::unwrap_used)]
    fn harbour_keep_roof_has_no_interior_valley() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::sync::Arc;

        let boxed = get_world_gen(
            Seed(1),
            Dimension::OVERWORLD,
            false,
            Vec::new(),
            String::new(),
        );
        let world_gen = Arc::from(boxed);
        crate::height::register_world_gen(Arc::clone(&world_gen));
        let plan = crate::plan::plan_for(1, -4, 5, &world_gen);
        let primary = plan
            .castle
            .keep_masses
            .iter()
            .copied()
            .find(|mass| mass.spec.inner && matches!(mass.spec.roof, RoofKind::Spire))
            .or_else(|| plan.castle.keep_masses.first().copied())
            .expect("harbour keep mass");
        let spec = primary.spec;
        let (cx, cz) = (spec.cx, spec.cz);
        let dump = spec.bounds().inflate(6);
        let hall = plan.castle.hall;
        let slice = crate::geom::Rect::new(
            dump.min_x.min(hall.min_x),
            dump.min_z.min(hall.min_z),
            dump.max_x.max(hall.max_x),
            dump.max_z.max(hall.max_z),
        );
        let blocks = planned_blocks_in(&plan, slice);

        println!(
            "keep {:?} hall {hall:?} spire cx={cx} cz={cz} r={} h={}",
            plan.castle.keep, spec.radius, spec.height
        );
        for mass in &plan.castle.keep_masses {
            println!(
                "mass cx={} cz={} r={} h={} shape={:?} roof={:?}",
                mass.spec.cx,
                mass.spec.cz,
                mass.spec.radius,
                mass.spec.height,
                mass.spec.shape,
                mass.spec.roof
            );
        }

        println!("--- x-y slice at spire cz={cz} ---");
        for x in slice.min_x..=slice.max_x {
            let kind = plan.occ.kind(x, cz);
            let mass = plan.castle.keep_mass_at(x, cz);
            let Some((y, tag)) = roof_structure_y(&blocks, x, cz) else {
                continue;
            };
            println!(
                "x={x:>6} y={y:<3} {tag:<8} kind={kind:?} roof={:?}",
                mass.map(|m| m.spec.roof)
            );
        }
        println!("--- z-y slice at spire cx={cx} ---");
        for z in slice.min_z..=slice.max_z {
            let kind = plan.occ.kind(cx, z);
            let mass = plan.castle.keep_mass_at(cx, z);
            let Some((y, tag)) = roof_structure_y(&blocks, cx, z) else {
                continue;
            };
            println!(
                "z={z:>6} y={y:<3} {tag:<8} kind={kind:?} roof={:?}",
                mass.map(|m| m.spec.roof)
            );
        }

        let mut valleys = Vec::new();
        let bounds = spec.bounds();
        for z in bounds.min_z..=bounds.max_z {
            for x in bounds.min_x..=bounds.max_x {
                let Some(mass) = plan.castle.keep_mass_at(x, z) else {
                    continue;
                };
                if mass.spec.cx != cx || mass.spec.cz != cz {
                    continue;
                }
                let Some((y, _)) = roof_structure_y(&blocks, x, z) else {
                    continue;
                };
                let dx = x - cx;
                let dz = z - cz;
                let d = dx.abs().max(dz.abs());
                if d == 0 {
                    continue;
                }
                let px = x - dx.signum();
                let pz = z - dz.signum();
                let Some((py, _)) = roof_structure_y(&blocks, px, pz) else {
                    continue;
                };
                if y > py {
                    valleys.push(format!(
                        "({x},{z}) y={y} cheb={d} inward ({px},{pz}) y={py}"
                    ));
                }
            }
        }
        assert!(
            valleys.is_empty(),
            "keep roof valley (far column higher than inward neighbor):\n{}",
            valleys.join("\n")
        );
    }
}
